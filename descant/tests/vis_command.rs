//! `dsc vis`, the picture viewer, run as the real binary. Neither case gets
//! as far as the screen.

use std::process::{Command, Output, Stdio};

fn dsc_vis(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dsc"))
        .arg("vis")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn vis_help_prints_its_usage() {
    let out = dsc_vis(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("usage: dsc vis"), "{text}");
}

#[test]
fn vis_without_pictures_fails() {
    let out = dsc_vis(&[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!out.stderr.is_empty(), "it says why");
}
