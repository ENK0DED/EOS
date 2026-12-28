//! Replay of parity/feedharness.py shared with eos-pvfeed.
use eos_data::{DataError, sequence::DataSequence, timestamp::instant_us};
use eos_loadfeed::support::{datetime, number};
use eos_parity::{Array, Call, Case, Report, Value as G};
use eos_providersettings::seams::{PredictionProviderIds, ProviderKind};
use eos_pydantic::{
    model,
    schema::ModelClass,
    value::{Dict, ModelInstance, Value},
};
use eos_requests::{Fixture, FixtureAnswer, Fixtures};
use eos_time::{
    context::{self, Clock, Context, Environ},
    datetime::DateTime,
    datetimeutil::Input,
    tzdb::TzSource,
};
use std::sync::Arc;

pub fn replay(name: &str, run: impl Fn(&Call) -> G) {
    replay_own(name, &[], run);
}
/// [`replay`] with the messages this port words differently on purpose.
pub fn replay_own(name: &str, own: &[(&str, Option<&str>)], run: impl Fn(&Call) -> G) {
    let mut report = Report::new();
    let case = Case::load(name).unwrap().own_messages(own).unwrap();
    for call in &case.calls {
        let ctx = call.args().get("ctx");
        let now = ctx.map_or(0, |v| v.get("now").unwrap().as_i64().unwrap());
        let mut c = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now));
        c.start_us = 1_718_446_830_123_456;
        c.pendulum_local = ctx.map(|v| v.get("local").unwrap().as_str().unwrap().to_string());
        let actual = context::with_context(c, || run(call));
        report.add(call.compare_result(actual));
    }
    report.finish();
}
pub fn value(g: &G) -> Value {
    match g {
        G::Null => Value::None,
        G::Int(n) => (*n).into(),
        G::Float(f) => (*f).into(),
        G::Bool(b) => (*b).into(),
        G::Str(s) => s.clone().into(),
        G::Map(d) => Value::Dict(Dict::from_str_pairs(
            d.iter().map(|(k, v)| (k.clone(), value(v))).collect(),
        )),
        G::List(l) => Value::List(l.iter().map(value).collect()),
        _ => panic!("not a JSON argument"),
    }
}
pub struct Ids(pub &'static [&'static str]);
impl PredictionProviderIds for Ids {
    fn prediction_provider_ids(&self, _: ProviderKind) -> Vec<String> {
        self.0.iter().map(|s| s.to_string()).collect()
    }
}
pub fn settings(class: &Arc<ModelClass>, data: &Value) -> Box<ModelInstance> {
    let Value::Model(m) = model::model_validate(class, data, None).unwrap() else {
        panic!()
    };
    m
}
pub fn fixtures(call: &Call) -> Fixtures {
    Fixtures::new(
        call.arg("fixtures")
            .unwrap()
            .as_list()
            .unwrap()
            .iter()
            .map(|f| {
                let text = |k| f.get(k).unwrap().as_str().unwrap().to_string();
                let answer = if f.get("error").is_ok() {
                    FixtureAnswer::Error(text("error"))
                } else {
                    FixtureAnswer::Reply {
                        status: f.get("status").unwrap().as_i64().unwrap() as u16,
                        headers: f
                            .get("headers")
                            .unwrap()
                            .as_list()
                            .unwrap()
                            .iter()
                            .map(|p| {
                                let pair = p.as_list().unwrap();
                                (
                                    pair[0].as_str().unwrap().into(),
                                    pair[1].as_str().unwrap().into(),
                                )
                            })
                            .collect(),
                        body: f.get("body").unwrap().as_array().unwrap().to_u8().unwrap(),
                    }
                };
                Fixture {
                    method: text("method"),
                    url: text("url"),
                    answer,
                }
            })
            .collect(),
    )
}
pub fn date(pair: &G) -> DateTime {
    let p = pair.as_list().unwrap();
    datetime(
        Input::Str(p[0].as_str().unwrap().into()),
        Some(p[1].as_str().unwrap()),
    )
    .unwrap()
}
/// Run `f` and return what it logs from `level` on, as `parity/logcapture.py` does.
pub fn logged<T>(level: eos_log::Level, f: impl FnOnce() -> T) -> (T, G) {
    let (value, entries) = eos_log::capture(level, f);
    let messages = G::list(entries.into_iter().map(|e| {
        G::list([
            G::from(e.level.name()),
            G::from(e.module),
            G::Str(e.message),
        ])
    }));
    (value, messages)
}
pub fn floats(f: &[f64]) -> G {
    G::Array(Array::from_f64(&[f.len()], f))
}
pub fn integers(v: &[i64]) -> G {
    G::Array(Array::from_i64(&[v.len()], v))
}
pub fn result(
    seq: &mut DataSequence,
    transport: &Fixtures,
    (error, messages): (Option<DataError>, G),
    events: Option<Vec<G>>,
) -> G {
    let class = seq.record_class().clone();
    let rows = seq.records().unwrap();
    let instants: Vec<_> = rows
        .iter()
        .map(|r| instant_us(r.date_time().unwrap()).unwrap())
        .collect();
    let zones = G::list(
        rows.iter()
            .map(|r| G::Str(r.date_time().unwrap().timezone_name().unwrap())),
    );
    let mut cols = vec![
        ("instants".into(), integers(&instants)),
        ("zones".into(), zones),
    ];
    for key in class.record_keys().into_iter().filter(|k| k != "date_time") {
        let mut values = Vec::new();
        let mut none = Vec::new();
        for row in rows {
            let v = class.get(row, &key).unwrap();
            values.push(number(&v).unwrap_or(f64::NAN));
            none.push(matches!(v, Value::None));
        }
        cols.push((
            key,
            G::map([
                ("float", floats(&values)),
                ("none", G::Array(Array::from_bool(&[rows.len()], &none))),
            ]),
        ));
    }
    let outcome = error.map_or(G::Null, |e| {
        G::list([G::Str(e.class.clone()), G::Str(e.py_str())])
    });
    let mut entries = vec![
        ("outcome", outcome),
        ("records", G::map(cols)),
        (
            "outgoing",
            G::list(transport.outgoing().into_iter().map(G::Str)),
        ),
        ("messages", messages),
    ];
    if let Some(events) = events {
        entries.push(("events", G::List(events)))
    }
    G::map(entries)
}
