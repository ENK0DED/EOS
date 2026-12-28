//! Offline worker integration. Reuse recorded HTTP inputs from the W28 and W30 replays.
#[allow(dead_code)]
#[path = "../../eos-loadfeed/tests/common/mod.rs"]
mod feed;
#[path = "../../eos-config/tests/support/mod.rs"]
mod support;
use eos_cache::{
    cache_in_file::{Control, Function, Signature},
    coreabc::Registry,
    filestore::set_tempdir,
};
use eos_config::config::ConfigEos;
use eos_coremodel::pyjson;
use eos_data::{
    Result,
    measurement::Measurement,
    timestamp::{datetime_in, instant_us},
};
use eos_http::{
    app::ResponseModel, encode::render_reply, eosroutes::ROUTES, log::MemoryLog, problem,
    request::Request, response::Response,
};
use eos_livepv::{Archive, State, handle, register, remote_akkudoktor};
use eos_loadfeed::{loadakkudoktor as load, loadvrm};
use eos_parity::Case;
use eos_prediction::{Inputs, Prediction, cache_request};
use eos_pvadapt::{
    provider::PROVIDER_ID,
    time::{HOUR, QUARTER, SECOND},
};
use eos_pvfeed::{AC, akkudoktor, forecastsolar, homeassistant, pvnode, solcast, vrm};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Fixture, Fixtures};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    tzdb::TzSource,
};
use serde_json::{Value as Json, json};
use support::World;

const NOW: i64 = 1774951200 * SECOND;
const PREFIX: &str = "/v1/prediction/pv-adaptive/";

fn clock<T>(us: i64, run: impl FnOnce() -> T) -> T {
    with_context(
        Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(us)),
        run,
    )
}
fn config(w: &World) -> ConfigEos {
    w.config(
        vec![
            ("EOS_DIR".into(), w.text.clone()),
            ("EOS_CONFIG_DIR".into(), w.text.clone()),
        ],
        Dict::new(),
        &Dict::new(),
    )
    .unwrap()
}
fn merge(c: &mut ConfigEos, data: Json) {
    let Value::Dict(d) = pyjson::loads(&data.to_string()).unwrap() else {
        panic!()
    };
    c.merge_settings_from_dict(&d).unwrap();
}
fn cache(w: &World) -> Registry {
    let cache = Registry::new();
    set_tempdir(&cache, Some(w.root.clone()));
    cache
}
/// Leave an answer in the file cache as the first release did, without checking it.
fn cache_former(c: &ConfigEos, cache: &Registry, id: &str, paths: &[&str], answer: Json) {
    let qualname = format!("{id}._request_forecast");
    let function = Function {
        name: "_request_forecast".into(),
        code_hash: format!("{qualname}:1"),
        qualname,
        signature: Signature(vec![]),
    };
    let answer = pyjson::loads(&answer.to_string()).unwrap();
    cache_request(c, paths, function, None)
        .unwrap()
        .call(cache, &[], &[], &Control::default(), |_, _| Ok(answer))
        .unwrap();
}
fn measurement(c: &ConfigEos) -> Measurement {
    Measurement::new(c.section("measurement").unwrap(), &[]).unwrap()
}
fn providers(c: &ConfigEos) -> Result<(Prediction, Archive)> {
    providers_with_sky(c, |_, _| {
        unreachable!("only adaptive PV uses this callback")
    })
}
fn providers_with_sky(
    c: &ConfigEos,
    sky: impl Fn(f64, f64) -> Result<[u8; 12]> + 'static,
) -> Result<(Prediction, Archive)> {
    let mut p = Prediction::new(c)?;
    p.set_updater(akkudoktor::ID, remote_akkudoktor)?;
    let archive = register(&mut p, sky, |transport, base, token, id| {
        assert_eq!(token, Some("dummy-token"));
        let url = format!("{}/api/states/{id}", base.unwrap());
        eos_loadfeed::support::request(transport, &url, &[], 30, None, None)?
            .json()
            .map_err(eos_loadfeed::support::http_error)
    })?;
    Ok((p, archive))
}

#[test]
fn remote_feeds_replay_and_refresh() -> Result<()> {
    for name in [
        "akkudoktor",
        "forecastsolar",
        "pvnode",
        "solcast",
        "homeassistant",
        "vrm",
    ] {
        let w = World::new(name);
        let mut c = config(&w);
        let (mut p, _) = providers(&c)?;
        let case = Case::inspect(&format!("pvfeed/{name}/update_data")).unwrap();
        let call = &case.calls[0];
        let id = call.arg("provider").unwrap().as_str().unwrap();
        let setup = call.arg("setup").unwrap();
        let mut general = Dict::new();
        for k in ["latitude", "longitude"] {
            general.insert(k.into(), feed::value(setup.get(k).unwrap()));
        }
        let pv = feed::value(call.arg("settings").unwrap());
        c.merge_settings_from_dict(&Dict::from_str_pairs(vec![
            ("pvforecast".into(), pv),
            ("general".into(), Value::Dict(general)),
        ]))
        .unwrap();
        merge(
            &mut c,
            json!({"prediction":{"hours":setup.get("hours").unwrap().as_i64().unwrap()}}),
        );
        for item in call.arg("before").unwrap().as_list().unwrap() {
            let pair = item.as_list().unwrap();
            let values = pair[1]
                .as_map()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), feed::value(v)))
                .collect();
            p.provider_by_id(id)?
                .sequence
                .update_value(&feed::date(&pair[0]), values)?;
        }
        let start = feed::date(setup.get("ems_start").unwrap());
        let t = feed::fixtures(call);
        let cache = cache(&w);
        let mut m = measurement(&c);
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
        let cacheable = !matches!(id, homeassistant::ID | vrm::ID);
        // An answer without values that the first release cached is not taken for a new one.
        for (former, paths, answer) in [
            (forecastsolar::ID, forecastsolar::CACHE_PATHS, json!([])),
            (pvnode::ID, pvnode::CACHE_PATHS, json!({"values":[]})),
            (solcast::ID, solcast::CACHE_PATHS, json!({"forecasts":[]})),
        ] {
            if former == id {
                clock(NOW, || cache_former(&c, &cache, id, paths, answer));
            }
        }
        let mut fetched = 0;
        for (i, force) in [false, false, true].into_iter().enumerate() {
            let time = NOW + i as i64 * SECOND;
            clock(time, || p.update_provider(id, &mut inputs, false, force))?;
            let base = p.provider_by_id(id)?;
            let expected = call
                .result()
                .unwrap()
                .get("records")
                .unwrap()
                .get(AC)
                .unwrap()
                .get("float")
                .unwrap()
                .as_array()
                .unwrap()
                .to_f64()
                .unwrap();
            let actual = base
                .sequence
                .key_to_raw_series(AC, None, None, false)?
                .values
                .as_floats();
            assert_eq!(actual.len(), expected.len(), "{name}");
            assert!(
                actual
                    .iter()
                    .zip(expected)
                    .all(|(&x, y)| x == y || (x.is_nan() && y.is_nan())),
                "{name}"
            );
            let stamp = if id == akkudoktor::ID && i == 1 {
                NOW
            } else {
                time
            };
            assert_eq!(
                instant_us(base.update_datetime.as_ref().unwrap())?,
                stamp,
                "{name}"
            );
            if i == 0 {
                fetched = t.outgoing().len();
                assert!(fetched > 0);
            }
            let requests = if cacheable && i > 0 { i } else { i + 1 };
            assert_eq!(t.outgoing().len(), fetched * requests, "{name}");
            assert!(t.unanswered().is_empty());
        }
    }
    Ok(())
}

#[test]
fn load_profiles_adjust_covered_hours_and_report_meter_state() -> Result<()> {
    let w = World::new("profiles");
    let mut c = config(&w);
    merge(
        &mut c,
        json!({"load":{"provider":load::ADJUSTED_ID,"loadakkudoktor":{"loadakkudoktor_year_energy_kwh":4300}},
        "measurement":{"load_emr_keys":["meter"]},"prediction":{"hours":12}}),
    );
    let (mut p, _) = providers(&c)?;
    let cache = cache(&w);
    let mut m = measurement(&c);
    let t = Fixtures::new(vec![]);
    let start = datetime_in(NOW, "Europe/Berlin")?;
    let run = |p: &mut Prediction, m: &mut Measurement, id, force| {
        p.update_provider(
            id,
            &mut Inputs::new(&c, m, Some(&start), &cache, &t),
            force,
            false,
        )
    };
    run(&mut p, &mut m, load::ID, false)?;
    assert!(p.provider_by_id(load::ID)?.update_datetime.is_none());
    run(&mut p, &mut m, load::ID, true)?;
    run(&mut p, &mut m, load::ADJUSTED_ID, false)?;
    assert!(!m.reported_warnings().is_empty());
    for (time, kwh) in [(NOW - HOUR, 10.), (NOW, 12.25)] {
        m.sequence.update_value(
            &datetime_in(time, "Europe/Berlin")?,
            vec![("meter".into(), Value::Float(kwh))],
        )?;
    }
    m.report_conversion_failure(load::ADJUSTED_ID, "failed");
    run(&mut p, &mut m, load::ADJUSTED_ID, false)?;
    assert!(m.reported_warnings().is_empty());
    let mut powers = |id| {
        p.provider_by_id(id)
            .unwrap()
            .sequence
            .key_to_raw_series(eos_loadfeed::POWER, None, None, true)
            .unwrap()
            .values
            .as_floats()
    };
    let plain = powers(load::ID);
    let adjusted = powers(load::ADJUSTED_ID);
    assert_eq!(plain.len(), 24);
    assert_eq!(plain[11], load::load_data(Some(4300.))?[89][0][11]);
    assert_eq!(adjusted[11], 2250.);
    assert_eq!(plain[10], adjusted[10]);
    assert!(t.outgoing().is_empty());

    // Silent for more than a week: warned about once, then a debug message.
    let later = datetime_in(NOW + 8 * 24 * HOUR, "Europe/Berlin")?;
    let mut inputs = Inputs::new(&c, &mut m, Some(&later), &cache, &t);
    let ((), entries) = eos_log::capture(eos_log::Level::Debug, || {
        for _ in 0..2 {
            p.update_provider(load::ADJUSTED_ID, &mut inputs, false, false)
                .unwrap();
        }
    });
    let levels: Vec<_> = entries
        .iter()
        .filter(|e| e.message.contains("load meter 'meter' last reported at"))
        .map(|e| e.level.name())
        .collect();
    assert_eq!(levels, ["WARNING", "DEBUG"]);
    Ok(())
}

#[test]
fn vrm_updates_and_an_unusable_solcast_answer_leaves_no_receipt_time() -> Result<()> {
    let w = World::new("receipt");
    let mut c = config(&w);
    merge(
        &mut c,
        json!({"load":{"provider":loadvrm::ID},"pvforecast":{"provider":solcast::ID,"solcast":{"site_id":"a","api_key":"dummy"}}}),
    );
    let (mut p, _) = providers(&c)?;
    let t = Fixtures::new(vec![
        Fixture::reply("GET","https://vrmapi.victronenergy.com/v2/installations/12345/stats",200,br#"{"success":true,"records":{"vrm_consumption_fc":[[1774951200000,330.125]],"solar_yield_forecast":[]},"totals":{}}"#),
        Fixture::reply("GET","https://api.solcast.com.au/rooftop_sites/a/forecasts",200,b"broken"),
    ]);
    let cache = cache(&w);
    let mut m = measurement(&c);
    let start = datetime_in(NOW, "Europe/Berlin")?;
    let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
    p.update_provider(loadvrm::ID, &mut inputs, false, false)?;
    let load = p.provider_by_id(loadvrm::ID)?;
    assert_eq!(
        load.sequence
            .key_to_raw_series(eos_loadfeed::POWER, None, None, true)?
            .values
            .as_floats(),
        [330.12]
    );
    assert!(
        p.update_provider(solcast::ID, &mut inputs, false, false)
            .is_err()
    );
    assert!(p.provider_by_id(solcast::ID)?.update_datetime.is_none());
    assert!(t.unanswered().is_empty());
    Ok(())
}

fn serve(
    c: &ConfigEos,
    archive: &Archive,
    target: &str,
    headers: Vec<(Vec<u8>, Vec<u8>)>,
    body: &str,
) -> Response {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let row = ROUTES.iter().find(|row| row.1 == path).unwrap();
    let request = Request {
        method: row.0.into(),
        path: path.into(),
        raw_path: path.as_bytes().into(),
        query_string: query.as_bytes().into(),
        headers,
        body: body.as_bytes().into(),
        ..Default::default()
    };
    handle(row, request.clone(), &mut State { config: c, archive })
        .and_then(|r| render_reply(r, &ResponseModel::None, row.2))
        .unwrap_or_else(|e| problem::handle(&e, &request, &MemoryLog::default()))
}

#[test]
fn replay_adaptive_rest_exchanges() {
    for case in [
        include_str!("../../../../parity/rest/golden/a/pvadaptive.json"),
        include_str!("../../../../parity/rest/golden/b/prediction.json"),
        include_str!("../../../../parity/rest/golden/d/measurement_reads.json"),
    ] {
        let case: Json = serde_json::from_str(case).unwrap();
        let w = World::new("rest");
        let mut c = config(&w);
        let archive = Archive::default();
        let mut count = 0;
        for exchange in case["exchanges"].as_array().unwrap() {
            let req = &exchange["request"];
            let target = req["target"].as_str().unwrap();
            if exchange["label"] == "configure" && case["case"] == "d/measurement_reads" {
                merge(
                    &mut c,
                    serde_json::from_str(req["body"]["text"].as_str().unwrap()).unwrap(),
                );
            }
            if !target.starts_with(PREFIX) {
                continue;
            }
            count += 1;
            let headers = req["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    (
                        pair[0].as_str().unwrap().to_lowercase().into_bytes(),
                        pair[1].as_str().unwrap().as_bytes().into(),
                    )
                })
                .collect();
            let at =
                eos_pvadapt::time::parse_instant(case["setup"]["now"].as_str().unwrap()).unwrap();
            let got = clock(at, || {
                serve(
                    &c,
                    &archive,
                    target,
                    headers,
                    req["body"]["text"].as_str().unwrap(),
                )
            });
            let expected = &exchange["response"];
            assert_eq!(
                got.status,
                expected["status"].as_u64().unwrap() as u16,
                "{} {got:?}",
                exchange["label"]
            );
            assert_eq!(
                String::from_utf8(got.body.clone()).unwrap(),
                expected["body"]["text"],
                "{}",
                exchange["label"]
            );
            for pair in expected["headers"].as_array().unwrap() {
                assert_eq!(
                    got.header(pair[0].as_str().unwrap()).unwrap(),
                    pair[1].as_str().unwrap().as_bytes()
                );
            }
        }
        assert!(count > 0);
    }
}

fn rest(c: &ConfigEos, archive: &Archive, operation: &str, data: Json) -> Json {
    let response = serve(
        c,
        archive,
        &format!("{PREFIX}{operation}"),
        vec![(b"content-type".to_vec(), b"application/json".to_vec())],
        &data.to_string(),
    );
    let body: Json = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(response.status, 200, "{body}");
    body
}

#[test]
fn whole_plant_flags_future_samples_and_archive_errors() {
    let w = World::new("validation");
    let mut c = config(&w);
    merge(
        &mut c,
        json!({"pvforecast":{
            "planes":[{"peakpower":5.0,"measurement_key":"micro","curtailment_key":"local_flag"}],
            "adaptive":{"total_measurement_key":"plant","total_curtailment_key":"plant_flag"}
        }}),
    );
    let archive = Archive::default();
    let sample = |key, value, offset| {
        let body = json!([{"key":key,"value":value,"date_time":NOW/SECOND+offset}]);
        clock(NOW, || {
            serve(
                &c,
                &archive,
                &format!("{PREFIX}samples"),
                vec![(b"content-type".to_vec(), b"application/json".to_vec())],
                &body.to_string(),
            )
        })
    };
    assert_eq!(sample("plant_flag", 1., 0).status, 200);
    assert_eq!(sample("local_flag", 2., 0).status, 200);
    for (response, reason) in [
        (sample("plant_flag", 2., 0), "Curtailment flags"),
        (sample("micro", 2., 1), "Future PV measurements"),
        (sample("plant", -1., 0), "PV production"),
    ] {
        assert_eq!(response.status, 422);
        assert!(String::from_utf8_lossy(&response.body).contains(reason));
    }
    let file = w.root.join("blocked");
    std::fs::write(&file, "file instead of directory").unwrap();
    merge(
        &mut c,
        json!({"database":{"provider":"SQLite"},"general":{"data_output_subpath":file}}),
    );
    // Only the next process tries to open the newly configured path.
    let response = serve(
        &c,
        &Archive::default(),
        &format!("{PREFIX}status"),
        vec![],
        "",
    );
    assert_eq!(response.status, 500);
    assert!(!String::from_utf8_lossy(&response.body).contains("blocked"));
}

#[test]
fn adaptive_learning_merges_samples_and_survives_restart() -> Result<()> {
    let w = World::new("learning");
    let mut c = config(&w);
    let case = Case::inspect("pvadapt/update_data").unwrap();
    let call = case
        .calls
        .iter()
        .find(|call| call.arg("history").unwrap().as_str().unwrap() == "cold")
        .unwrap();
    let arg = |k| call.arg(k).unwrap().as_str().unwrap();
    let settings: Json = serde_json::from_str(arg("settings")).unwrap();
    merge(
        &mut c,
        json!({
            "general":{"latitude":50.,"longitude":10.},
            "database":{"provider":"SQLite"},
            "measurement":{"channels":settings["channels"]},
            "pvforecast":{"provider":PROVIDER_ID,"planes":settings["planes"],"adaptive":settings["adaptive"]}
        }),
    );
    let sky_calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let calls = sky_calls.clone();
    let (mut p, archive) = providers_with_sky(&c, move |lat, lon| {
        assert_eq!((lat, lon), (50., 10.));
        calls.set(calls.get() + 1);
        if calls.get() > 2 {
            return Err(eos_data::DataError::runtime("Missing turbidity file"));
        }
        Ok([72, 74, 85, 88, 90, 90, 85, 91, 85, 71, 68, 71])
    })?;
    let t = Fixtures::from_json(&format!("[{}]", arg("fixture"))).unwrap();
    let mut m = measurement(&c);
    let cache = cache(&w);
    let start = datetime_in(NOW, "Europe/Berlin")?;
    let run = |p: &mut Prediction, m: &mut Measurement, t: &Fixtures, now, force| {
        let mut inputs = Inputs::new(&c, m, Some(&start), &cache, t);
        let delays = std::cell::RefCell::new(Vec::new());
        let wait = |s| delays.borrow_mut().push(s);
        inputs.wait = &wait;
        clock(now, || {
            p.update_provider(PROVIDER_ID, &mut inputs, false, force)
        })?;
        Ok::<_, eos_data::DataError>(delays.into_inner())
    };
    assert!(run(&mut p, &mut m, &t, NOW, false)?.is_empty());
    assert_eq!(t.outgoing().len(), 1);
    let status = clock(NOW, || rest(&c, &archive, "status", Json::Null));
    assert_eq!(status["state"], "reference_missing");
    assert_eq!(status["storage"]["persistent"], true);
    let latest = clock(NOW, || rest(&c, &archive, "latest", Json::Null));
    assert_eq!(latest[0]["target_ms"], NOW / 1000);
    assert_eq!(latest[0]["signature"], status["signature"]);
    assert_eq!(
        latest.as_array().unwrap().len(),
        p.provider_by_id(PROVIDER_ID)?.sequence.len()
    );
    // Alternate ordinary EOS readings with direct adaptive imports. Together they
    // cover the first quarter of the previously issued forecast.
    // Out-of-window and future readings cannot contribute.
    for i in [-48, 0, 2, 4] {
        m.sequence.update_value(
            &datetime_in(NOW + i * 300 * SECOND, "Europe/Berlin")?,
            vec![("micro".into(), 330.0.into())],
        )?;
    }
    let next = NOW + QUARTER;
    let batch = json!([{"date_time":NOW/SECOND+300,"key":"micro","value":330.},
        {"date_time":next/SECOND,"key":"micro","value":330.}]);
    assert_eq!(
        clock(next, || rest(&c, &archive, "samples", batch))["updated"],
        2
    );
    run(&mut p, &mut m, &t, next, false)?;
    assert_eq!(t.outgoing().len(), 1);
    let status = clock(next, || rest(&c, &archive, "status", Json::Null));
    assert_eq!(status["storage"]["records"]["samples"], 4);
    let comparison = clock(next, || {
        rest(&c, &archive, "comparisons?days=1&limit=1", Json::Null)
    });
    assert_eq!(comparison[0]["actual_w"], 330.);
    assert_eq!(comparison[0]["issue_ms"], NOW / 1000);
    assert_eq!(comparison[0]["target_ms"], NOW / 1000);
    assert_eq!(
        comparison[0]["plant_adaptive_w"],
        latest[0]["plant_adaptive_w"]
    );
    assert_eq!(
        clock(next, || rest(
            &c,
            &archive,
            &format!("comparisons?since_ms={}", next / 1000 + 1),
            Json::Null
        )),
        json!([])
    );
    run(&mut p, &mut m, &t, next + SECOND, false)?;
    assert_eq!(sky_calls.get(), 3);
    let outage = Fixtures::new(vec![]);
    assert_eq!(run(&mut p, &mut m, &outage, next + SECOND, true)?, [2, 4]);
    assert_eq!(outage.outgoing().len(), 3);
    assert_eq!(sky_calls.get(), 3);
    assert_eq!(
        instant_us(
            p.provider_by_id(PROVIDER_ID)?
                .update_datetime
                .as_ref()
                .unwrap()
        )?,
        next
    );
    drop(archive);
    drop(p);
    let reopened = Archive::default();
    assert_eq!(
        clock(next, || rest(&c, &reopened, "status", Json::Null)),
        status
    );
    assert_eq!(
        clock(next, || rest(&c, &reopened, "comparisons", Json::Null)),
        comparison
    );
    let delayed = Archive::default();
    delayed.bind_storage(&c)?;
    merge(&mut c, json!({"database":{"provider":"NoDB"}}));
    assert_eq!(rest(&c, &reopened, "status", Json::Null), status);
    assert_eq!(rest(&c, &delayed, "status", Json::Null), status);
    // Reading the status alone leaves the archive as it is, also an empty one.
    let folder = w.root.join("output/adaptive-pv");
    let archive = folder.join("rust-sqlite.sqlite3");
    let files = || {
        let read = |entry: std::io::Result<std::fs::DirEntry>| {
            let path = entry.unwrap().path();
            (path.clone(), std::fs::read(path).unwrap())
        };
        let files = std::fs::read_dir(&folder).unwrap().map(read);
        files.collect::<std::collections::BTreeMap<_, _>>()
    };
    merge(&mut c, json!({"database":{"provider":"SQLite"}}));
    drop((reopened, delayed));
    let before = files();
    assert_eq!(before.len(), 1);
    let read = Archive::default();
    assert!(read.stored_status()?.is_none(), "no storage chosen");
    read.bind_storage(&c)?;
    assert_eq!(read.stored_status()?.unwrap()["state"], status["state"]);
    assert_eq!(files(), before);
    let content = std::fs::read(&archive).unwrap();
    std::fs::write(&archive, "").unwrap();
    assert!(read.stored_status()?.is_none());
    assert_eq!(files(), [(archive.clone(), vec![])].into());
    std::fs::write(&archive, content).unwrap();
    let reopened = Archive::default();
    reopened.bind_storage(&c)?;
    merge(&mut c, json!({"database":{"provider":"NoDB"}}));
    let memory = Archive::default();
    assert_eq!(
        rest(&c, &memory, "status", Json::Null)["state"],
        "initializing"
    );
    merge(&mut c, json!({"database":{"provider":"SQLite"}}));
    assert_eq!(rest(&c, &reopened, "status", Json::Null), status);
    // The cached weather depends on the adaptive settings, not on those of the local backend.
    for (backend, requests) in [("akkudoktor", 0), ("adaptive", 1), ("adaptive", 0)] {
        merge(&mut c, json!({"pvforecast":{backend:{"forecast_days":5}}}));
        let (mut p, _) = providers_with_sky(&c, |_, _| Ok([72; 12]))?;
        let t = Fixtures::from_json(&format!("[{}]", arg("fixture"))).unwrap();
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
        clock(next, || {
            p.update_provider(PROVIDER_ID, &mut inputs, false, false)
        })?;
        assert_eq!(t.outgoing().len(), requests, "{backend}");
    }
    Ok(())
}
