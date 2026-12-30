//! The entities and energy settings of Home Assistant, read from a stand-in on 127.0.0.1 with
//! its REST API and its WebSocket.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use eos_requests::Network;
use eos_requests::websocket::accept_key;
use eos_server::home;
use serde_json::{Value, json};

/// What the stand-in tells. `None` for an endpoint that fails.
#[derive(Clone, Default)]
struct HomeAssistant {
    states: Option<String>,
    config: Option<String>,
    /// The answers to the commands of the WebSocket by their type.
    commands: Option<Value>,
}

impl HomeAssistant {
    /// Serve one read of the home: its API, and what it was asked.
    fn serve(self) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
        let api = format!("http://{}/api", listener.local_addr().expect("the address"));
        // Without a list of states nothing else is asked.
        let list = |states: &String| states.starts_with('[');
        let connections = if self.states.as_ref().is_some_and(list) {
            3
        } else {
            1
        };
        let thread = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for (stream, _) in (0..connections).map(|_| listener.accept().expect("a connection")) {
                let mut stream = BufReader::new(stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert_ne!(stream.read_line(&mut head).expect("a request"), 0);
                }
                let path = head.split(' ').nth(1).expect("a path").to_owned();
                asked.push(path.clone());
                let body = match path.as_str() {
                    "/api/websocket" => {
                        assert!(!head.contains("test-token"));
                        self.talk(stream, &head, &mut asked);
                        continue;
                    }
                    "/api/states" => &self.states,
                    "/api/config" => &self.config,
                    other => panic!("asked for {other}"),
                };
                assert!(head.contains("Authorization: Bearer test-token\r\n"));
                let answer = match body {
                    Some(body) => {
                        let length = body.len();
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{body}")
                    }
                    None => "HTTP/1.1 500 Failed\r\nContent-Length: 0\r\n\r\n".to_owned(),
                };
                let stream = stream.get_mut();
                stream.write_all(answer.as_bytes()).expect("the answer");
            }
            asked
        });
        (api, thread)
    }

    fn talk(&self, mut stream: BufReader<TcpStream>, head: &str, asked: &mut Vec<String>) {
        let Some(commands) = &self.commands else {
            let refused = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
            stream.get_mut().write_all(refused).expect("the answer");
            return;
        };
        let key = head.split("Sec-WebSocket-Key: ").nth(1).expect("a key");
        let key = accept_key(key.lines().next().expect("a line"));
        let upgraded = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {key}\r\n\r\n"
        );
        stream.get_mut().write_all(upgraded.as_bytes()).expect("ok");
        send(&mut stream, &json!({"type": "auth_required"}));
        let auth = receive(&mut stream);
        assert_eq!(auth, json!({"type": "auth", "access_token": "test-token"}));
        send(&mut stream, &json!({"type": "auth_ok"}));
        let requests: Vec<_> = (0..4).map(|_| receive(&mut stream)).collect();
        // Home Assistant answers in any order.
        for request in requests.iter().rev() {
            let kind = request["type"].as_str().expect("a type");
            asked.push(kind.to_owned());
            let id = &request["id"];
            send(
                &mut stream,
                &match commands.get(kind) {
                    Some(result) => {
                        json!({"id": id, "type": "result", "success": true, "result": result})
                    }
                    None => json!({"id": id, "type": "result", "success": false,
                        "error": {"code": "not_found", "message": "test-token"}}),
                },
            );
        }
    }
}

fn send(stream: &mut BufReader<TcpStream>, message: &Value) {
    let text = message.to_string();
    let mut frame = vec![0x81, 126];
    frame.extend(u16::try_from(text.len()).expect("a length").to_be_bytes());
    frame.extend(text.as_bytes());
    stream.get_mut().write_all(&frame).expect("sent");
}

fn receive(stream: &mut BufReader<TcpStream>) -> Value {
    let mut head = [0; 6];
    stream.read_exact(&mut head).expect("a frame");
    assert!((0x80..0x80 + 126).contains(&head[1]), "a short frame");
    let mut payload = vec![0; usize::from(head[1] & 0x7f)];
    stream.read_exact(&mut payload).expect("a payload");
    for (byte, mask) in payload.iter_mut().zip(head[2..].iter().cycle()) {
        *byte ^= mask;
    }
    serde_json::from_slice(&payload).expect("JSON")
}

fn household() -> HomeAssistant {
    let state = |entity_id: &str, state: &str, attributes: Value| {
        json!({"entity_id": entity_id, "state": state, "attributes": attributes,
            "last_changed": "2026-09-16T08:00:00+00:00",
            "last_updated": "2026-09-16T10:00:00.5+00:00", "context": {"user_id": "u"}})
    };
    let states = json!([
        state(
            "sensor.solar",
            "2140",
            json!({"friendly_name": "Solar power",
            "unit_of_measurement": "W", "device_class": "power", "state_class": "measurement",
            "latitude": 48.137, "access_token": "secret"})
        ),
        state(
            "sensor.battery_soc",
            "61",
            json!({"friendly_name": 7, "unit_of_measurement": "%"})
        ),
        state(
            "person.ada",
            "Office",
            json!({"friendly_name": "Ada", "latitude": 48.137})
        ),
        state(
            "device_tracker.phone",
            "home",
            json!({"device_class": "private"})
        ),
        state("sensor.hidden", "1", json!({})),
        state("sensor.disabled", "1", json!({})),
        state("light.kitchen", "on", json!({})),
        state("sensor.car_latitude", "48.137", json!({})),
        state("sensor.car_position", "48.137, 11.575", json!({})),
        state("sensor.whereabouts", "Main street 1", json!({})),
        // A broken integration.
        {"state": "7"},
        null,
        {"entity_id": "sensor.bare", "state": "7", "attributes": null},
    ]);
    let registered = |entity_id: &str, more: Value| {
        let mut entry = json!({"entity_id": entity_id, "platform": "test", "area_id": null,
            "device_id": null, "hidden_by": null, "disabled_by": null, "unique_id": "1"});
        let entry_fields = entry.as_object_mut().expect("an object");
        entry_fields.extend(more.as_object().expect("an object").clone());
        entry
    };
    HomeAssistant {
        states: Some(states.to_string()),
        config: Some(
            json!({"country": "DE", "currency": "EUR", "latitude": 48.137, "location_name": "x"})
                .to_string(),
        ),
        commands: Some(json!({
            "config/area_registry/list": [
                {"area_id": "roof", "name": "Roof"}, {"area_id": "cellar", "name": "Cellar"}],
            "config/device_registry/list": [
                {"id": "d1", "area_id": "cellar", "name": "INV-1", "name_by_user": "Inverter"},
                {"id": "d2", "area_id": null, "name": "Battery", "name_by_user": null}],
            "config/entity_registry/list": [
                registered("sensor.solar", json!({"area_id": "roof", "device_id": "d1"})),
                registered("sensor.battery_soc", json!({"device_id": "d1", "platform": "modbus"})),
                registered("device_tracker.phone", json!({"device_id": "d2"})),
                registered("sensor.hidden", json!({"hidden_by": "user"})),
                registered("sensor.disabled", json!({"disabled_by": "integration"})),
                registered("sensor.whereabouts", json!({"unique_id": "ab_geocoded_location"})),
                {"entity_id": 7}],
            "energy/get_prefs": {
                "energy_sources": [{"type": "solar", "stat_energy_from": "sensor.solar_energy"},
                    {"type": "grid", "flow_from": [null, {"stat_energy_from": "sensor.in"}], "flow_to": 1},
                    null, {"type": 7}],
                "device_consumption": [{"stat_consumption": "sensor.washer"}, "washer"],
                "device_consumption_water": []},
        })),
    }
}

fn read(served: HomeAssistant) -> (Option<Value>, Vec<String>) {
    let (api, server) = served.serve();
    let home = home::read_home(&Network::new(), &api, "test-token");
    let home = home.map(|home| serde_json::to_value(home).expect("JSON"));
    (home, server.join().expect("the stand-in"))
}

fn entity(id: &str, name: &str, state: &str, more: Value) -> Value {
    let mut entity = json!({"entity_id": id, "name": name, "state": state, "area": null,
        "device": null, "integration": null, "unit": null, "device_class": null,
        "state_class": null, "changed": "2026-09-16T10:00:00.5+00:00"});
    let fields = entity.as_object_mut().expect("an object");
    fields.extend(more.as_object().expect("an object").clone());
    entity
}

#[test]
fn entities_have_names_and_rooms_and_nothing_private() {
    let (home, asked) = read(household());
    assert_eq!(
        home.expect("a home"),
        json!({
            "entities": [
                entity("device_tracker.phone", "device_tracker.phone", "home",
                    json!({"device": "Battery", "integration": "test"})),
                entity("person.ada", "Ada", "not_home", json!({})),
                entity("sensor.bare", "sensor.bare", "7", json!({"changed": null})),
                entity("sensor.battery_soc", "sensor.battery_soc", "61", json!({"unit": "%",
                    "area": "Cellar", "device": "Inverter", "integration": "modbus"})),
                entity("sensor.solar", "Solar power", "2140", json!({"unit": "W",
                    "device_class": "power", "state_class": "measurement", "area": "Roof",
                    "device": "Inverter", "integration": "test"})),
            ],
            "energy": {
                "energy_sources": [{"type": "solar", "stat_energy_from": "sensor.solar_energy"},
                    {"type": "grid", "flow_from": [{"stat_energy_from": "sensor.in"}]}],
                "device_consumption": [{"stat_consumption": "sensor.washer"}]},
            "country": "DE",
            "currency": "EUR",
        })
    );
    // Nothing that changes anything.
    assert_eq!(
        asked,
        [
            "/api/states",
            "/api/config",
            "/api/websocket",
            "energy/get_prefs",
            "config/entity_registry/list",
            "config/device_registry/list",
            "config/area_registry/list"
        ]
    );
}

#[test]
fn entities_do_not_need_the_rest() {
    // Without the WebSocket and the settings.
    let (home, _) = read(HomeAssistant {
        config: None,
        commands: None,
        ..household()
    });
    let home = home.expect("a home");
    let entities = home["entities"].as_array().expect("a list");
    assert!(
        entities
            .iter()
            .any(|entity| entity["entity_id"] == "sensor.solar")
    );
    for entity in entities {
        for field in ["area", "device", "integration"] {
            assert!(entity[field].is_null(), "{entity}");
        }
    }
    for field in ["energy", "country", "currency"] {
        assert!(home[field].is_null(), "{field}");
    }

    // Without an energy dashboard, and with a registry of an unknown form.
    let mut other = household();
    let commands = other.commands.as_mut().and_then(Value::as_object_mut);
    let commands = commands.expect("the commands");
    commands.remove("energy/get_prefs");
    commands.insert("config/area_registry/list".to_owned(), json!("none"));
    let home = read(other).0.expect("a home");
    assert!(home["energy"].is_null());
    let solar = home["entities"].as_array().and_then(|list| list.last());
    let solar = solar.expect("an entity");
    assert_eq!(
        [&solar["area"], &solar["device"]],
        [&Value::Null, &json!("Inverter")]
    );
}

#[test]
fn there_is_no_home_without_entities() {
    for states in [None, Some("{".to_owned()), Some("{}".to_owned())] {
        let (home, asked) = read(HomeAssistant {
            states,
            ..household()
        });
        assert_eq!(home, None);
        // It asks for nothing else then.
        assert_eq!(asked, ["/api/states"]);
    }
}
