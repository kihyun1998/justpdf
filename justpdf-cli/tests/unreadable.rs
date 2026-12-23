use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use justpdf_core::crypto::{EncryptionConfig, EncryptionMethod, Permissions};
use justpdf_core::writer::DocumentModifier;
use justpdf_core::{IndirectRef, PdfDocument, PdfObject};

const USER_PW: &str = "user123";

const PLAIN: &[&[&str]] = &[
    &["split", "--pages", "1"],
    &[
        "encrypt",
        "--user-password",
        USER_PW,
        "--owner-password",
        "o",
    ],
    &["clean"],
    &["compress"],
];
const ENCRYPTED: &[&[&str]] = &[
    &["decrypt", "--password", USER_PW],
    &["compress", "--password", USER_PW],
];

fn healthy(encrypted: bool) -> (Vec<u8>, u32) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressible.pdf");
    let doc = PdfDocument::open(&fixture).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let probe = modifier.add_object(PdfObject::String(b"probe".to_vec()));
    if encrypted {
        modifier.set_encryption(EncryptionConfig {
            user_password: USER_PW.as_bytes().to_vec(),
            owner_password: b"owner456".to_vec(),
            permissions: Permissions::allow_all(),
            method: EncryptionMethod::AES128,
            encrypt_metadata: true,
        });
    }
    (modifier.build().unwrap(), probe.obj_num)
}

fn broken(encrypted: bool) -> (Vec<u8>, u32) {
    let (mut bytes, num) = healthy(encrypted);
    let header = format!("\n{num} 0 obj");
    let at = bytes
        .windows(header.len())
        .position(|w| w == header.as_bytes())
        .unwrap();
    bytes[at + 1..at + header.len()].fill(b'x');
    (bytes, num)
}

fn run(dir: &Path, args: &[&str], input: &[u8]) -> (Output, PathBuf) {
    let source = dir.join("in.pdf");
    let out = dir.join(format!("{}.pdf", args[0]));
    std::fs::write(&source, input).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_justpdf"))
        .arg(args[0])
        .arg(&source)
        .args(&args[1..])
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    (output, out)
}

fn warnings(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.starts_with("warning: "))
        .map(str::to_string)
        .collect()
}

fn assert_written_without(out: &Path, num: u32) {
    let mut doc = PdfDocument::open(out).unwrap();
    doc.authenticate(USER_PW.as_bytes()).unwrap();
    assert_eq!(justpdf_core::page::page_count(&doc).unwrap(), 1);
    let probe = IndirectRef {
        obj_num: num,
        gen_num: 0,
    };
    assert_eq!(doc.resolve(&probe).unwrap(), PdfObject::Null);
}

#[test]
fn an_unreadable_object_is_warned_about_and_exits_3() {
    let dir = tempfile::tempdir().unwrap();
    for (commands, encrypted) in [(PLAIN, false), (ENCRYPTED, true)] {
        let (input, num) = broken(encrypted);
        for args in commands {
            let (output, out) = run(dir.path(), args, &input);

            let warned = warnings(&output);
            assert_eq!(warned.len(), 1, "{args:?}: {output:?}");
            let prefix = format!("warning: object {num} 0 could not be read and was left out: ");
            let error = warned[0].strip_prefix(&prefix);
            assert!(error.is_some_and(|e| !e.is_empty()), "{args:?}: {warned:?}");
            assert_eq!(output.status.code(), Some(3), "{args:?}");
            assert_written_without(&out, num);
            std::fs::remove_file(&out).unwrap();
        }
    }
}

#[test]
fn an_input_read_whole_exits_0_without_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    for (commands, encrypted) in [(PLAIN, false), (ENCRYPTED, true)] {
        let (input, _) = healthy(encrypted);
        for args in commands {
            let (output, _) = run(dir.path(), args, &input);
            assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
            assert_eq!(warnings(&output), [""; 0], "{args:?}");
        }
    }
}

#[test]
fn help_lists_the_exit_codes() {
    let output = Command::new(env!("CARGO_BIN_EXE_justpdf"))
        .arg("--help")
        .output()
        .unwrap();
    let help = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        help.contains("3  The output was written without the objects that could not be read"),
        "{help}"
    );
}
