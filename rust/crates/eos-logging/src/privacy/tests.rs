use super::*;

/// The filter of an installation in Berlin. The values are made up.
fn known() -> Known {
    let mut found = Found::default();
    for secret in [
        "eyJ0b2tlbg.abc-DEF_123",
        "two lines\nof token",
        "p/w é&1",
        "cat4",
    ] {
        found.secret(secret);
    }
    found.credentials("http://eos:pa%20ss@dvhub.local/x?apikey=k3yk3y&format=json");
    for (name, value) in [
        ("base_url", "http://Home.Mueller.example:8123"),
        ("notify_url", "https://eos:pw@[fd00::5]:1880/x"),
        ("host", "192.168.7.5"),
        ("mdns_host", "mueller-pi"),
        ("host", "mosquitto"),
        ("base_url", "https://müller.example/api"),
        ("base_url", "https://dvhub.online"),
        ("host", "0.0.0.0"),
        ("entity_id", "sensor.pv"),
    ] {
        found.host(name, value);
    }
    found.number("latitude", 52.520_008);
    found.number("longitude", 13.404_954);
    found.folders = vec![
        ("/srv/eos/cache".into(), "<cache>"),
        ("/srv/eos".into(), "<data>"),
        ("/data".into(), "<data>"),
        ("/home/ken/.config/eos".into(), "<config>"),
    ];
    let mut known = Known::default();
    known.learn(found);
    known
}

#[track_caller]
fn check(cases: &[(&str, &str)]) {
    let known = known();
    let wrong: Vec<_> = cases
        .iter()
        .filter(|(text, clean)| known.clean(text) != *clean)
        .map(|(text, clean)| format!("{text}\n  got  {}\n  not  {clean}", known.clean(text)))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn secrets_in_every_form() {
    check(&[
        ("sent eyJ0b2tlbg.abc-DEF_123.", "sent ***."),
        ("sent eyJ0b2tlbg%2Eabc%2ddef", "sent eyJ0b2tlbg%2Eabc%2ddef"),
        ("sent eyJ0b2tlbg%2Eabc%2dDEF%5F123", "sent ***"),
        // Raw, and as `repr` and JSON escape the line break.
        ("x two lines\nof token y", "x *** y"),
        (r"x 'two lines\nof token' y", "x '***' y"),
        (r"x two lines\u000Aof token y", "x *** y"),
        ("q=p%2Fw+%C3%A9%261", "q=***"),
        (r"q=p/w \xe9&1 or p\/w \u00e9&1", "q=*** or ***"),
        // Of a configured URL, encoded and not.
        (
            "login pa ss or pa%20ss, key k3yk3y as json",
            "login *** or ***, key *** as json",
        ),
        // Cut in the middle.
        ("the server said eyJ0b2tlbg.ab", "the server said ***"),
        (
            "the server said eyJ0b... (900 bytes)",
            "the server said ***... (900 bytes)",
        ),
        // A short one is a word, not a part of one.
        ("cat4 concat4 cat42", "*** concat4 cat42"),
        ("nothing private", "nothing private"),
    ]);
}

#[test]
fn headers_and_pairs() {
    check(&[
        (
            "Authorization: Bearer abc.def, retry\nnext",
            "Authorization: ***\nnext",
        ),
        (
            "{'Authorization': 'Bearer a b', 'Accept': 'x'}",
            "{'Authorization': ***, 'Accept': 'x'}",
        ),
        ("('Authorization', 'Token a b')", "('Authorization', ***)"),
        ("with Bearer abcd9 and more", "with Bearer *** and more"),
        ("with bearer secretword", "with bearer ***"),
        (
            "Basic ZW9zOnB3 refused, Token 12ab refused",
            "Basic *** refused, Token *** refused",
        ),
        (
            r"Invalid leading whitespace, reserved character(s), or return character(s) in header value: 'Bearer ab\ncd'",
            "Invalid leading whitespace, reserved character(s), or return character(s) in header value: ***",
        ),
        (
            "dsn host=db password=hunter22 user=eos",
            "dsn host=db password=*** user=eos",
        ),
        ("password='it is' x", "password=*** x"),
        (
            r#"{"access_token": "abc", "n": 1}"#,
            r#"{"access_token": ***, "n": 1}"#,
        ),
        ("{'token': 'cut off", "{'token': ***"),
        ("X-API-Key: a1b2c3d4", "X-API-Key: ***"),
        // Ordinary text stays.
        (
            "No access token available. Set 'elecprice.tibber.access_token'.",
            "No access token available. Set 'elecprice.tibber.access_token'.",
        ),
        ("token: Field required", "token: Field required"),
        (
            "Basic authentication failed, token expired",
            "Basic authentication failed, token expired",
        ),
        (
            "Token invalid, bearer token missing",
            "Token invalid, bearer token missing",
        ),
    ]);
}

#[test]
fn urls_keep_scheme_host_and_port() {
    check(&[
        (
            "404 Client Error: Not Found for url: http://ha.local:8123/api/states/sensor.pv?x=1",
            "404 Client Error: Not Found for url: http://ha.local:8123",
        ),
        (
            "mqtt://user:p@ss@[::1]:1883/x), next",
            "mqtt://[::1]:1883), next",
        ),
        ("'https://ken@api.example/v1'", "'https://api.example'"),
        ("http://user:pa/ss@host/x", "http://***"),
        ("http://user/ss@host/x", "http://***"),
        ("http://h/p?mail=a@b.c", "http://h"),
        ("See https://example.org.", "See https://example.org."),
        (
            "HTTPConnectionPool(host='10.0.0.5', port=80): Max retries exceeded with url: /a/b?key=1 (Caused by X)",
            "HTTPConnectionPool(host='10.0.0.5', port=80): Max retries exceeded with url: *** (Caused by X)",
        ),
        (
            "Invalid URL 'dvhub/secret/x': No scheme supplied. Perhaps you meant https://dvhub/secret/x?",
            "Invalid URL ***: No scheme supplied. Perhaps you meant https://dvhub",
        ),
        ("Failed to parse: ken:x@y:z/secret", "Failed to parse: ***"),
        ("eos:geheim@dvhub:80/x", "***dvhub:80***"),
        ("dvhub:80/geheim and dvhub/x?k=v", "dvhub:80*** and ***"),
        (
            "500 Server Error: Ken Miller\nHome for url: https://x.de/",
            "500 Server Error: Internal Server Error for url: https://x.de",
        ),
        ("HTTP Error 404: no Ken here", "HTTP Error 404: Not Found"),
        ("file:///home/ken/x.json", "file://***"),
    ]);
}

#[test]
fn configured_hosts_and_no_others() {
    check(&[
        (
            "401 Client Error: Unauthorized for url: http://home.mueller.example:8123/api/x",
            "401 Client Error: Unauthorized for url: http://<host>:8123",
        ),
        (
            "HTTPConnectionPool(host='home.mueller.example', port=8123): Max retries exceeded \
             with url: /api/x (Caused by NameResolutionError(\"Failed to resolve \
             'home.mueller.example' ([Errno -2] Name or service not known)\"))",
            "HTTPConnectionPool(host='<host>', port=8123): Max retries exceeded \
             with url: *** (Caused by NameResolutionError(\"Failed to resolve \
             '<host>' ([Errno -2] Name or service not known)\"))",
        ),
        ("HOME.MUELLER.EXAMPLE:80, 192.168.7.5", "<host>:80, <host>"),
        (
            "192.168.7.50 and 1192.168.7.5",
            "192.168.7.50 and 1192.168.7.5",
        ),
        (
            "mqtt://[fd00::5]:1883 or fd00::5",
            "mqtt://[<host>]:1883 or <host>",
        ),
        ("no route to mueller-pi.", "no route to <host>."),
        (
            "adapter.mosquitto.port at mosquitto:1883",
            "adapter.mosquitto.port at <host>:1883",
        ),
        ("Start the mosquitto add-on", "Start the mosquitto add-on"),
        (
            "https://müller.example/a, xn--mller-kva.example",
            "https://<host>, <host>",
        ),
        (
            "https://dvhub.online/api on 0.0.0.0:8503",
            "https://dvhub.online on 0.0.0.0:8503",
        ),
        (
            "https://api.open-meteo.com/v1?x=1",
            "https://api.open-meteo.com",
        ),
        ("sensor.pv", "sensor.pv"),
    ]);
}

#[test]
fn places_and_folders() {
    check(&[
        ("latitude=52.5&longitude=13", "latitude=***&longitude=***"),
        (
            "'lat': 1.25, lon: -7, LNG 8.123456",
            "'lat': ***, lon: ***, LNG ***",
        ),
        ("Latitude of 48 is flat 3", "Latitude of *** is flat 3"),
        // The configured ones without a name: rounded, cut, exact.
        ("at 52.52/13.40", "at ***/***"),
        ("at 52.52000 or 13.40495", "at *** or ***"),
        ("at (52.5, 13.4)", "at (***, ***)"),
        ("52.5 kWh, 13.4 ct, 52.61 W", "52.5 kWh, 13.4 ct, 52.61 W"),
        (
            "Cannot read /srv/eos/measurement.json.",
            "Cannot read <data>/measurement.json.",
        ),
        (
            "'/srv/eos/cache/a.pkl', /srv/eos",
            "'<cache>/a.pkl', <data>",
        ),
        (
            "/srv/eos-old/a /mnt/data/b /database",
            "/srv/eos-old/a /mnt/data/b /database",
        ),
        (
            "/home/ken/.config/eos/EOS.config.json",
            "<config>/EOS.config.json",
        ),
        (
            "/home/other/x.csv and /Users/ken",
            "<home>/x.csv and <home>",
        ),
    ]);
}

#[test]
fn rejected_input_goes_and_its_reason_stays() {
    check(&[
        (
            "Date string Main St 1 does not match any known formats.",
            "Date string *** does not match any known formats.",
        ),
        (
            "Provider W fails: Open-Meteo schema change. `hourly` expected to be part of Open-Meteo data: {'a': 'Main St'}.",
            "Provider W fails: Open-Meteo schema change. `hourly` expected to be part of Open-Meteo data: ***",
        ),
        (
            "Clearoutside schema change. Could not get '<h2>Generated:', got None from b'<html>'.",
            "Clearoutside schema change. Could not get '<h2>Generated:', got None from ***",
        ),
        (
            "1 validation error for Prices\nprices.3.value\n  Input should be a valid number \
             [type=float_type, input_value={'street': 'A, 1', input_t'}, input_type=dict]\n    \
             For further information visit https://errors.pydantic.dev/2.14/v/float_type",
            "1 validation error for Prices\nprices.3.value\n  Input should be a valid number \
             [type=float_type, input_type=dict]\n    \
             For further information visit https://errors.pydantic.dev",
        ),
        ("[type=x, input_value='cut", "[type=x, "),
        (
            "Unable to parse string [Main St 1]",
            "Unable to parse string [***]",
        ),
        (
            "Invalid isoformat string: 'Main St' at 3",
            "Invalid isoformat string: *** at 3",
        ),
        (
            "could not convert string to float: 'Main St'",
            "could not convert string to float: ***",
        ),
        (
            "('Connection aborted.', BadStatusLine('Main St'))",
            "('Connection aborted.', BadStatusLine(***))",
        ),
    ]);
}

#[test]
fn the_message_of_a_service_is_cut_after_the_filter() {
    let text = |tail: &str| format!("Tibber GraphQL error: {}{tail}", "a ".repeat(98));
    assert_eq!(known().clean(&text("bcde")), text("bcde"));
    assert_eq!(known().clean(&text("bcdef")), text("bcde..."));
    // The token crosses the limit: none of it is left.
    assert_eq!(
        known().clean(&text("eyJ0b2tlbg.abc-DEF_123 x")),
        text("***")
    );
}

#[test]
fn former_values_stay_known_within_a_bound() {
    let mut known = known();
    let mut found = Found::default();
    found.secret("replacement");
    known.learn(found);
    assert_eq!(known.clean("eyJ0b2tlbg.abc-DEF_123 replacement"), "*** ***");
    for n in 0..2 * FORMER {
        let mut found = Found::default();
        found.secret(&format!("secret number {n}"));
        known.learn(found);
    }
    assert!(known.secrets.len() <= FORMER + 1);
}
