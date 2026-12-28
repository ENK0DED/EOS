//! Dispatch and bulk operations of parity/targets/datacontainer.py.
mod common;

use common::{
    columns, context, datetime, encode, encode_series, error, logged, parity_record, setup,
};
use eos_data::DataError;
use eos_data::container::DataContainer;
use eos_data::provider::Provider;
use eos_data::record::RecordClass;
use eos_data::sequence::SeriesQuery;
use eos_data::series::Series;
use eos_data::timestamp::instant_us;
use eos_parity::{Call, Case, Error, Report, Value as G};
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::Value;
use eos_time::context::with_context;

struct Inputs {
    active: Vec<G>,
    failing: Vec<G>,
    calls: Vec<G>,
}

fn outcome(result: eos_data::Result<G>) -> G {
    result.unwrap_or_else(|e| error(&e))
}

fn run(call: &Call) -> Result<G, Error> {
    let mut inputs = Inputs {
        active: call.arg("active")?.as_list()?.to_vec(),
        failing: call.arg("failing")?.as_list()?.to_vec(),
        calls: Vec::new(),
    };
    let force = call.arg("force")?.as_bool()?;
    let mut group = DataContainer::new(Vec::new());
    let date = datetime("2024-10-26T22:00:00+00:00", "Europe/Berlin")?;
    for (name, power) in [("Source", 4.5), ("Second", 5.5)] {
        let p = Provider::new(
            name,
            parity_record(None),
            move |c: &Inputs| c.active.contains(&G::Str(name.into())),
            move |_, c, flag| {
                c.calls.push(G::list([G::Str(name.into()), G::Bool(flag)]));
                if c.failing.contains(&G::Str(name.into())) {
                    Err(DataError::value("offline"))
                } else {
                    Ok(())
                }
            },
        );
        group.providers.push(Box::new(p));
        group
            .provider_by_id(name)
            .map_err(setup)?
            .sequence_mut()
            .update_value(&date, vec![("power_w".into(), Value::Float(power))])
            .map_err(setup)?;
    }
    let other = RecordClass::new("OtherRecord", None, &[], |builder| {
        let optional = Type::Optional(Box::new(Type::Float));
        builder.field("other_w", optional, Field::default(Value::None))
    });
    group.providers.push(Box::new(Provider::new(
        "Other",
        other,
        |c: &Inputs| c.active.contains(&G::Str("Other".into())),
        |_, c, flag| {
            c.calls
                .push(G::list([G::Str("Other".into()), G::Bool(flag)]));
            Ok(())
        },
    )));
    let mut out = vec![
        match group.update_data(&mut inputs, force, !force) {
            Ok(()) => G::Null,
            Err(e) if e.class == "RuntimeError" => G::list(
                e.message
                    .lines()
                    .filter(|s| s.starts_with("Provider "))
                    .map(|s| G::Str(s.into())),
            ),
            Err(e) => return Err(setup(e)),
        },
        G::list(inputs.calls.clone()),
        G::list(group.record_keys(&inputs).into_iter().map(G::Str)),
        G::list(group.record_keys_writable(&inputs).into_iter().map(G::Str)),
    ];
    for id in ["Second", "unknown"] {
        out.push(outcome(
            group
                .provider_by_id(id)
                .map(|p| G::Str(p.db_namespace().into())),
        ));
    }
    let q = SeriesQuery::default();
    let raw = |g: &mut DataContainer<Inputs>| {
        outcome(
            g.key_to_raw_series(&inputs, "power_w", None, None, true)
                .map(|s| encode_series(&s)),
        )
    };
    out.push(raw(&mut group));
    out.push(outcome(
        group
            .key_to_series(&inputs, "power_w", &q)
            .map(|s| encode_series(&s)),
    ));
    out.push(outcome(
        group
            .key_to_array(&inputs, "power_w", &q)
            .map(|c| G::map(columns(&c))),
    ));
    out.push(outcome(
        group
            .key_to_series(&inputs, "absent", &q)
            .map(|s| encode_series(&s)),
    ));
    for keys in [
        vec![],
        vec!["power_w".into(), "power_w".into()],
        vec!["absent".into()],
    ] {
        out.push(outcome(
            group
                .keys_to_dataframe(&inputs, &keys, &q)
                .and_then(|frame| {
                    let index = frame
                        .index
                        .unwrap_or_default()
                        .iter()
                        .map(instant_us)
                        .collect::<eos_data::Result<Vec<_>>>()?;
                    Ok(G::list(frame.columns.into_iter().map(|c| {
                        encode_series(&Series::new(Some(c.name), index.clone(), c.values))
                    })))
                }),
        ));
    }
    out.push(outcome(
        group
            .key_delete_by_datetime(&inputs, "power_w", None, None)
            .map(|()| G::Null),
    ));
    out.push(raw(&mut group));
    out.push(outcome(group.save().map(G::Bool)));
    out.push(outcome(group.load().map(G::Bool)));
    out.push(outcome(group.db_get_stats().map(|v| encode(&v))));
    out.push(outcome(group.db_vacuum().map(|()| G::Null)));
    out.push(outcome(group.db_compact().map(|()| G::Null)));
    Ok(G::list(out))
}

#[test]
fn providers() -> Result<(), Error> {
    let case = Case::load("data/container/run")?;
    let mut report = Report::new();
    for call in &case.calls {
        let (result, messages) = logged(|| with_context(context(call)?, || run(call)));
        report.add(call.compare_result(G::list([result?, messages])));
    }
    report.finish();
    Ok(())
}
