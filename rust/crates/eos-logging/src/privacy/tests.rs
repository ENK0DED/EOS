use super::*;

/// The filter of an installation. The values are made up.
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
    found.credentials("https://a.example:8080/x?event=optimization_completed&email=user@a.example");
    found.credentials("https://a.example/hooks/T0/a1b2c3d4e5f6a7b8c9d0?sig=x-Y_z9");
    found.credentials("https://a.example/key/g5R48CA_XoUM3zn2EzhSle6t");
    found.credentials("https://a.example/eos-battery1-optimization?id=sensor.eos_battery1_power");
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
fn everything_else_stays() {
    for text in [
        "404 Client Error: Not Found for url: http://ha.local:8123/api/states/sensor.pv?x=1",
        "HTTPConnectionPool(host='192.168.7.5', port=8123): Max retries exceeded",
        "latitude=52.52&longitude=13.405 of /srv/eos/measurement.json in /home/ken",
        "Input should be a valid integer [type=int_parsing, input_value='A', input_type=str]",
        "Unknown timezone 'Main Street'.",
        "GET /v1/prediction/series?key=loadforecast_power_w",
        "Optimization notification to https://a.example/x?event=optimization_completed failed",
        "https://a.example:8080?email=user@a.example",
        "eos-battery1-optimization: Failed to update sensor.eos_battery1_power",
    ] {
        assert_eq!(known().clean(text), text);
    }
    check(&[
        (
            "mqtt://user:p@ss@[::1]:1883/x, next",
            "mqtt://user:***@[::1]:1883/x, next",
        ),
        (
            "http://h/p?mail=a@b.c&at=12:30",
            "http://h/p?mail=a@b.c&at=12:30",
        ),
        ("GET /x?access_token=abc&n=1", "GET /x?access_token=***&n=1"),
        (
            "https://a.example/x?pwd=hunter2",
            "https://a.example/x?pwd=***",
        ),
        (
            "https://ha.example/api/webhook/0123abcd failed",
            "https://ha.example/api/webhook/*** failed",
        ),
        (
            "https://a.example/hooks/T0/a1b2c3d4e5f6a7b8c9d0?sig=x-Y_z9 failed",
            "https://a.example/hooks/T0/***?sig=*** failed",
        ),
        ("/key/g5R48CA_XoUM3zn2EzhSle6t", "/key/***"),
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
    }
    for part in [
        "http://a.example/x?token=abc ",
        "token=a:b@c ",
        "a.",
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
