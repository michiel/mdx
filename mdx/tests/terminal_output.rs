use std::process::Command;

#[test]
fn document_errors_do_not_print_filename_controls() {
    let output = Command::new(env!("CARGO_BIN_EXE_mdx"))
        .arg("missing-directory/report\x1b\u{9b}\x07.md")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("Failed to load document"));
    assert!(!error.contains(['\x1b', '\u{9b}', '\x07']));
    assert!(error.contains("report.md"));
}
