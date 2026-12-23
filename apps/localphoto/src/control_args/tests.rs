use super::*;

const CHOSEN: &str = "a-token-the-user-chose-0123456789";

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

fn control(args: &[&str]) -> Result<Option<u16>, String> {
    let mut control = ControlArg::default();
    let mut args = strings(args).into_iter();
    while let Some(a) = args.next() {
        assert!(control.consume(&a, &mut args), "{a}");
    }
    control.port()
}

/// The error never repeats what stood in the port's place: it may be a token.
#[test]
fn control_needs_a_port_from_1_to_65535() {
    let need = "--control needs a port number from 1 to 65535";
    assert_eq!(control(&["--control"]), Err(need.into()));
    for bad in ["nope", "0", "70000", "-1", "", "--memory"] {
        assert_eq!(control(&["--control", bad]), Err(need.into()));
        assert_eq!(control(&[&format!("--control={bad}")]), Err(need.into()));
    }
    assert_eq!(control(&["--control", "7980"]), Ok(Some(7980)));
    assert_eq!(control(&["--control", " 18001 "]), Ok(Some(18001)));
    assert_eq!(control(&["--control=65535"]), Ok(Some(65535)));
    assert_eq!(control(&["--control", "7980", "--control=7981"]), Err("--control given twice".into()));
    assert_eq!(control(&[]), Ok(None));
}

#[test]
fn other_arguments_are_not_control() {
    let mut control = ControlArg::default();
    let mut args = strings(&["7980"]).into_iter();
    for other in ["--controls", "--control-token", "photo.jpg", "--memory"] {
        assert!(!control.consume(other, &mut args), "{other}");
    }
    assert_eq!(args.next().as_deref(), Some("7980"));
    assert_eq!(control.port(), Ok(None));
}

#[test]
fn control_port_variable_is_a_port_or_unset() {
    assert_eq!(env_control_port(None), Ok(None));
    assert_eq!(env_control_port(Some("".into())), Ok(None));
    assert_eq!(env_control_port(Some("7980".into())), Ok(Some(7980)));
    let need = "LOCALPHOTO_CONTROL_PORT needs a port number from 1 to 65535";
    assert_eq!(env_control_port(Some("nope".into())), Err(need.into()));
    assert_eq!(env_control_port(Some("0".into())), Err(need.into()));
}

#[test]
fn the_token_leaves_the_arguments_and_needs_a_port() {
    let (token, rest) = split_token(strings(&["--control", "7980", "--control-token", CHOSEN, "photo.jpg"]));
    assert_eq!(rest, ["--control", "7980", "photo.jpg"], "the token is never taken for a file");
    let channel = control_channel(Ok(Some(7980)), None, token).unwrap();
    assert_eq!(channel, Some((7980, Some(Token::parse(CHOSEN).unwrap()))));
    // The port may come from the environment; `--control` wins over it.
    let (token, _) = split_token(strings(&[&format!("--control-token={CHOSEN}")]));
    assert_eq!(control_channel(Ok(None), Some("7981".into()), token.clone()).unwrap().map(|(port, _)| port), Some(7981));
    assert_eq!(control_channel(Ok(Some(7980)), Some("nope".into()), token.clone()).unwrap().map(|(port, _)| port), Some(7980));
    let e = control_channel(Ok(None), None, token).unwrap_err();
    assert!(e.contains("--control PORT") && !e.contains(CHOSEN), "{e}");
    assert_eq!(control_channel(Ok(None), None, Ok(None)), Ok(None));
    let e = control_channel(Ok(None), Some(CHOSEN.into()), Ok(None)).unwrap_err();
    assert_eq!(e, "LOCALPHOTO_CONTROL_PORT needs a port number from 1 to 65535");
}

/// `--help` and `--version` among the other arguments still win over a wrong token.
#[test]
fn a_wrong_token_is_reported_after_the_other_arguments_are_read() {
    for bad in [&["--control-token", "short", "--help"][..], &["--control-token", "--help"], &["--help", "--control-token"]] {
        let (token, rest) = split_token(strings(bad));
        assert!(rest.iter().any(|a| a == "--help"), "{rest:?}");
        let e = control_channel(Ok(Some(7980)), None, token).unwrap_err();
        assert!(e.contains("--control-token") && !e.contains("short"), "{e}");
    }
}

#[test]
fn an_unknown_option_is_named_without_its_value() {
    assert_eq!(unknown_option(&format!("--control-tokn={CHOSEN}")).as_deref(), Some("unknown option `--control-tokn`"));
    assert_eq!(unknown_option("--what").as_deref(), Some("unknown option `--what`"));
    for option in ["--control-token-file".to_owned(), format!("--control-token-file={CHOSEN}")] {
        let e = unknown_option(&option).unwrap();
        assert!(e.contains("localphoto-cli") && !e.contains(CHOSEN), "{e}");
    }
    // `split_token` already has what is wrong with it.
    for told in ["--control-token", "--control-token=short"] {
        assert_eq!(unknown_option(told), None);
    }
    for file in ["photo.jpg", "-photo=1.jpg", "a=b.jpg"] {
        assert_eq!(unknown_option(file), None);
    }
}
