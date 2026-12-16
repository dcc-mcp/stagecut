use super::*;

fn typed(text: &str) -> TerminalStep {
    TerminalStep::Type {
        text: text.to_owned(),
        cps: Some(10),
    }
}

fn play(steps: &[TerminalStep]) -> (Vec<TimedOutput>, vt100::Parser) {
    let (cols, rows, events, _) = compile_script(20, 6, steps).unwrap();
    let mut parser = vt100::Parser::new(rows, cols, 0);
    for i in 0..events.len() {
        play_event(&mut parser, &events[i..]);
    }
    (events, parser)
}

#[test]
fn typed_flags_and_wide_arguments_move_as_units_without_changing_the_command() {
    let cmd = "$ stagecut --spotlight --输出中文";
    let (events, parser) = play(&[typed(cmd)]);
    let rows: Vec<_> = parser.screen().rows(0, 20).take(3).collect();
    assert_eq!(rows, ["$ stagecut", "--spotlight", "--输出中文"]);
    assert_eq!(events.len(), cmd.chars().count());
    let original: String = events.into_iter().map(|e| e.text).collect();
    assert_eq!(original, cmd);

    let (_, exact) = play(&[typed("12345678 --spotlight")]);
    assert_eq!(exact.screen().cursor_position(), (0, 20));
    let (_, long) = play(&[typed("run 123456789012345678901")]);
    assert_eq!(
        long.screen().rows(0, 20).next().unwrap(),
        "run 1234567890123456"
    );
}

#[test]
fn multiline_redaction_survives_enter_and_preserves_the_newline() {
    let (mut events, _) = play(&[typed("demo\ncode")]);
    redact_events(&mut events, &["demo\ncode".into()], false);
    let text: String = events.into_iter().map(|e| e.text).collect();
    assert_eq!(text, "••••\r\n••••");
}

#[test]
fn enter_returns_to_column_zero_in_one_keystroke() {
    for eol in ["\n", "\r\n"] {
        let (events, parser) = play(&[
            typed(&format!("$ demo{eol}")),
            TerminalStep::Output {
                text: "done\n".into(),
                delay_ms: 40,
            },
            typed("$ "),
        ]);
        assert_eq!(parser.screen().contents(), "$ demo\ndone\n$ ");
        assert_eq!(parser.screen().cursor_position(), (2, 2));
        assert_eq!(events[6].text, "\r\n");
        assert_eq!(events[7].at_ms, 740.);
    }
}

#[test]
fn wrapping_at_the_margin_does_not_add_blank_lines_or_indent_output() {
    let (_, parser) = play(&[typed("12345678901234567890\n1234567890123456789中\nok")]);
    let rows: Vec<_> = parser.screen().rows(0, 20).take(4).collect();
    assert_eq!(
        rows,
        ["12345678901234567890", "1234567890123456789", "中", "ok"]
    );
    assert_eq!(parser.screen().cursor_position(), (3, 2));
}

#[test]
fn progress_updates_can_still_overwrite_the_same_line() {
    let (_, parser) = play(&[TerminalStep::Output {
        text: "10%\r90%\r\n\nok".into(),
        delay_ms: 0,
    }]);
    assert_eq!(parser.screen().contents(), "90%\n\nok");
}

#[test]
fn pipe_boundaries_preserve_unicode_and_normalize_newlines_once() {
    let data = "部署中…\r\n🚀\n10%\r90%".as_bytes();
    for split in 0..=data.len() {
        let mut result = String::new();
        read_pipe(data[..split].chain(&data[split..]), |s| result.push_str(&s)).unwrap();
        assert_eq!(result, "部署中…\r\n🚀\r\n10%\r90%", "split at {split}");
    }
}

#[test]
fn small_previews_wrap_scripts_and_replay_after_a_resize_or_seek() {
    let spec: TerminalSpec = serde_json::from_value(serde_json::json!({
        "input":{"mode":"script","steps":[
            {"kind":"type","text":"$ run --first --second --third --fourth --fifth --last\n","cps":100},
            {"kind":"output","text":"ok","delay_ms":20}
        ]}
    })).unwrap();
    let term = TerminalRenderer::compile(&spec, Path::new(".")).unwrap();
    let preview = term.render_at(1000., 280, 300);
    {
        let guard = term.cache.lock().unwrap();
        let screen = guard.parser.screen();
        assert!(screen.size().1 < 55);
        assert!(screen.cursor_position().0 > 1);
        assert!(screen.contents().ends_with("--last\nok"));
    }
    term.render_at(1000., 960, 540);
    assert_eq!(
        term.cache.lock().unwrap().parser.screen().cursor_position(),
        (1, 2)
    );
    term.render_at(0., 280, 300);
    assert_eq!(term.cache.lock().unwrap().parser.screen().contents(), "$");
    assert_eq!(preview, term.render_at(1000., 280, 300));
}

#[test]
fn redaction_covers_typed_prefixes_overlaps_and_split_output() {
    let steps = [
        TerminalStep::Type {
            text: "a=密钥ab".into(),
            cps: Some(10),
        },
        TerminalStep::Output {
            text: "aba!\n".into(),
            delay_ms: 50,
        },
    ];
    let (_, _, mut events, _) = compile_script(80, 24, &steps).unwrap();
    let times: Vec<_> = events.iter().map(|e| e.at_ms).collect();
    redact_events(
        &mut events,
        &["aba".into(), "密钥a".into(), "".into()],
        false,
    );
    assert_eq!(events.iter().map(|e| e.at_ms).collect::<Vec<_>>(), times);
    assert_eq!(events[2].text, "•");
    let text: String = events.into_iter().map(|e| e.text).collect();
    assert_eq!(text, "a=•••••••!\r\n");
}

#[test]
fn auto_redact_preserves_color_codes_and_sanitizes_title_and_cast() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("fixture.cast"),
        concat!(
            "{\"version\":2,\"width\":80,\"height\":24}\n",
            "[0.0,\"o\",\"mail=demo\\u001b[32m@\"]\n",
            "[0.5,\"o\",\"test.org\\u001b[0m ok\"]\n"
        ),
    )
    .unwrap();
    let spec: TerminalSpec = serde_json::from_value(serde_json::json!({
        "auto_redact": true,
        "title": "/home/demo/bin",
        "input": {"mode":"cast","path":"fixture.cast"}
    }))
    .unwrap();
    let term = TerminalRenderer::compile(&spec, dir.path()).unwrap();
    assert_eq!(
        term.review_text(),
        "••••••••••/bin\nmail=••••\x1b[32m•••••••••\x1b[0m ok"
    );
    assert_eq!(term.events[1].at_ms, 500.);
    term.render_at(500., 280, 300);
    assert_eq!(term.cache.lock().unwrap().parser.screen().size(), (24, 80));
}
