use super::*;

/// The filter of an installation in Berlin. The values are made up.
fn known() -> Known {
    let mut found = Known::default();
    for secret in [
        "eyJ0b2tlbg.abc-DEF_123",
        "two lines\nof token",
        "correct horse battery",
        "cat4",
    ] {
        found.secret(secret);
    }
    found.credentials("http://eos:pa%20ss@dvhub.local/x?apikey=k3yk3y&format=json");
    for (name, value) in [
        ("base_url", "http://Home.Mueller.example:8123"),
        ("notify_url", "https://eos:pw@[fd00:0:0::5]:1880/x"),
        ("base_url", "http://%68ouse.private:8123/ken's path"),
        ("base_url", "http://ken:pa/ss@slash.example/x"),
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
    found.folders = [
        ("/srv/eos", "<data>"),
        ("/srv/eos/cache", "<cache>"),
        ("/data", "<data>"),
        ("/home/ken/.config/eos", "<config>"),
        ("PrivateInstallation", "<data>"),
        ("data", "<data>"),
        ("data/cache", "<cache>"),
    ]
    .map(|(folder, name)| (folder.to_owned(), name))
    .into();
    found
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
fn secrets_as_they_are() {
    check(&[
        ("sent eyJ0b2tlbg.abc-DEF_123.", "sent ***."),
        // Whole, and one line of it.
        ("x two lines\nof token y", "x *** y"),
        ("x two lines\\nof token y", "x ***\\n*** y"),
        // Of a configured URL, encoded and not.
        (
            "login pa ss or pa%20ss, key k3yk3y as json",
            "login *** or ***, key *** as json",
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
            "failed for http://ha.local:8123/api/states/sensor.pv?x=1",
            "failed for http://ha.local:8123",
        ),
        (
            "mqtt://user:p@ss@[::1]:1883/x), next",
            "mqtt://[::1]:1883), next",
        ),
        ("'https://ken@api.example/v1'", "'https://api.example'"),
        ("http://h/p?mail=a@b.c", "http://h"),
        ("See https://example.org.", "See https://example.org."),
        // A URL ends at white space only.
        ("http://h/ken's/secret'more next", "http://h next"),
        (
            r#"{"url":"http://h/a","key":"b"} x"#,
            r#"{"url":"http://h"} x"#,
        ),
        // In doubt all of it goes.
        ("http://user:pa/ss@host/x y", "http://*** y"),
        ("http://user/ss@host/x", "http://***"),
        ("http://h','http://i/x y", "http://*** y"),
        ("file:///home/ken/x.json", "file://***"),
    ]);
}

#[test]
fn configured_hosts_and_no_others() {
    check(&[
        (
            "401 Client Error for url: http://home.mueller.example:8123/api/x",
            "401 Client Error for url: http://<host>:8123",
        ),
        (
            "HTTPConnectionPool(host='home.mueller.example', port=8123): (Caused by \
             NameResolutionError(\"Failed to resolve 'home.mueller.example' ([Errno -2])\"))",
            "HTTPConnectionPool(host='<host>', port=8123): (Caused by \
             NameResolutionError(\"Failed to resolve '<host>' ([Errno -2])\"))",
        ),
        // However it is written, here and in the settings.
        (
            "http://%68ouse.private:8123, http://house.private:8123, HOUSE.%70rivate.",
            "http://<host>:8123, http://<host>:8123, <host>.",
        ),
        (
            "mqtt://[fd00::5]:1883, fd00::5: refused, [FD00:0000:0::0005]",
            "mqtt://[<host>]:1883, <host>: refused, [<host>]",
        ),
        ("http://[fd00::5%25eth0]/x", "http://[<host>]"),
        ("::ffff:192.168.7.5, fd00::50", "<host>, fd00::50"),
        ("HOME.MUELLER.EXAMPLE:80, 192.168.7.5", "<host>:80, <host>"),
        ("https://slash.example", "https://<host>"),
        (
            "192.168.7.50 and 1192.168.7.5",
            "192.168.7.50 and 1192.168.7.5",
        ),
        ("cam.home.mueller.example", "<host>"),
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
        ("sensor.pv at 12:30:45", "sensor.pv at 12:30:45"),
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
        // Relative folders, as they are configured.
        (
            "PrivateInstallation/db/x, './PrivateInstallation', MyPrivateInstallation",
            "<data>/db/x, './<data>', MyPrivateInstallation",
        ),
        (
            "data/cache/x and data/db; the data of data.py, no metadata/x",
            "<cache>/x and <data>/db; the data of data.py, no metadata/x",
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
fn a_folder_is_known_as_configured_and_where_it_is() {
    let mut found = Known::default();
    found.folder("./PrivateInstallation/", "<data>");
    let absolute = std::env::current_dir().unwrap().join("PrivateInstallation");
    for folder in ["PrivateInstallation", absolute.to_str().unwrap()] {
        assert_eq!(
            found.clean(&format!("{folder}/db/sqlitedatabase")),
            "<data>/db/sqlitedatabase"
        );
    }
    let mut found = Known::default();
    found.folder("/", "<data>");
    assert_eq!(found.clean("a / b"), "a / b");
}

#[test]
fn rejected_input_goes_and_its_reason_stays() {
    check(&[
        (
            "port\n  Input should be a valid integer [type=int_parsing, input_value='A, \
             input_type=str] 1', input_type=str]\n    For further information",
            "port\n  Input should be a valid integer [type=int_parsing, input_value=***\n    For \
             further information",
        ),
        (
            "Date string Main St 1\nBerlin does not match any known formats.",
            "Date string ***",
        ),
        (
            "Unable to parse string [Main St 1] x",
            "Unable to parse string ***",
        ),
        (
            "could not convert string to float: 'Main St'",
            "could not convert string to float: ***",
        ),
        (
            "invalid literal for int() with base 10: 'Main St'",
            "invalid literal for int() with base 10: ***",
        ),
    ]);
}

#[test]
fn a_long_message_is_cut_after_a_word_and_before_the_filter() {
    let known = known();
    let filler = "word ".repeat(LONGEST / 5);
    let cut = |text: String| {
        let clean = known.clean(&text);
        let (start, note) = clean.split_once(" ... (cut: ").unwrap();
        assert!(note.ends_with(&format!(" of {} bytes)", text.len())));
        start.to_owned()
    };
    assert_eq!(cut(format!("{filler}words and more")), filler.trim_end());
    // Neither the beginning of a word nor of a secret with several words is left.
    for secret in ["eyJ0b2tlbg.abc-DEF_123", "correct horse battery"] {
        for end in 1..secret.len() {
            let start = &filler[..filler.len() - 5 * end.div_ceil(5)];
            let text = format!("{start}{secret} {filler}");
            let clean = cut(text);
            assert!(
                clean.trim_end_matches("***").trim_end().ends_with("word"),
                "{end}: {}",
                &clean[clean.len() - 40..]
            );
        }
    }
    assert_eq!(cut("x".repeat(2 * LONGEST)), "");
}

#[test]
fn the_time_grows_with_the_length_only_up_to_the_limit() {
    let mut known = known();
    for n in 0..FORMER {
        known.secret(&format!("secret number {n}"));
        known.host("host", &format!("host{n}.example"));
    }
    for part in [
        "http://a.example/x?token=abc ",
        "token=a:b@c ",
        "a.",
        "fd00::5:",
        "%41",
        "52.52/",
        "'",
        "a://",
    ] {
        let text = part.repeat(1_200_000 / part.len());
        let started = std::time::Instant::now();
        let clean = known.clean(&text);
        assert!(started.elapsed().as_secs() < 2, "{part}");
        // A line of the log file with this message is one that the endpoint reads.
        assert!(clean.len() * 18 < 1 << 20, "{part}: {}", clean.len());
    }
}

#[test]
fn the_last_former_values_stay_known() {
    let mut known = known();
    let learn = |known: &mut Known, secret: &str| {
        let mut found = Known::default();
        found.secret(secret);
        known.learn(found);
    };
    learn(&mut known, "replacement");
    assert_eq!(known.clean("eyJ0b2tlbg.abc-DEF_123 replacement"), "*** ***");
    for n in 0..=FORMER {
        learn(&mut known, &format!("secret number {n}!"));
    }
    assert_eq!(known.secrets.len(), FORMER + 1);
    assert_eq!(
        known.clean("replacement secret number 0! secret number 256!"),
        "replacement *** ***"
    );
}
