use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use justpdf_core::crypto::{EncryptionConfig, EncryptionMethod, Permissions};
use justpdf_core::object::PdfDict;
use justpdf_core::writer::DocumentModifier;
use justpdf_core::{PdfDocument, PdfObject};

const FLAG: &str = "--allow-invalidating-signatures";
const PASSWORD: &str = "user123";

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_justpdf"))
}

fn append_only_input(dir: &Path, encrypted: bool) -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressible.pdf");
    let doc = PdfDocument::open(&fixture).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let catalog_num = modifier.catalog_ref().obj_num;
    let mut catalog = modifier
        .find_object_pub(catalog_num)
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    let mut acroform = PdfDict::new();
    acroform.insert(b"Fields".to_vec(), PdfObject::Array(vec![]));
    acroform.insert(b"SigFlags".to_vec(), PdfObject::Integer(3));
    catalog.insert(b"AcroForm".to_vec(), PdfObject::Dict(acroform));
    modifier.set_object(catalog_num, PdfObject::Dict(catalog));
    if encrypted {
        modifier.set_encryption(EncryptionConfig {
            user_password: PASSWORD.as_bytes().to_vec(),
            owner_password: b"owner456".to_vec(),
            permissions: Permissions::allow_all(),
            method: EncryptionMethod::AES128,
            encrypt_metadata: true,
        });
    }
    let path = dir.join(if encrypted {
        "signed-enc.pdf"
    } else {
        "signed.pdf"
    });
    std::fs::write(&path, modifier.build().unwrap()).unwrap();
    path
}

fn sig_flags(path: &Path) -> Option<i64> {
    let mut doc = PdfDocument::open(path).unwrap();
    if doc.is_encrypted() {
        doc.authenticate(PASSWORD.as_bytes()).unwrap();
    }
    let catalog = doc.resolve(doc.catalog_ref().unwrap()).unwrap();
    match catalog.as_dict()?.get(b"AcroForm")? {
        PdfObject::Dict(d) => d.get_i64(b"SigFlags"),
        _ => None,
    }
}

fn run(dir: &Path, args: &[&str], input: &Path, allow: bool) -> (Output, PathBuf) {
    let out = dir.join("out.pdf");
    let _ = std::fs::remove_file(&out);
    let mut cmd = bin();
    cmd.arg(args[0])
        .arg(input)
        .args(&args[1..])
        .arg("-o")
        .arg(&out);
    if allow {
        cmd.arg(FLAG);
    }
    (cmd.output().unwrap(), out)
}

fn assert_refused_then_written(args: &[&str], encrypted: bool) {
    let dir = tempfile::tempdir().unwrap();
    let input = append_only_input(dir.path(), encrypted);

    let (output, out) = run(dir.path(), args, &input, false);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
    assert!(stderr.contains(FLAG), "{args:?}: {stderr}");
    assert!(!out.exists(), "{args:?} wrote an output");

    let (output, out) = run(dir.path(), args, &input, true);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?} with {FLAG}: {stderr}");
    assert_eq!(sig_flags(&out), Some(3), "{args:?}");
}

#[test]
fn compress_refuses_a_signed_input() {
    assert_refused_then_written(&["compress", "--preset", "low"], false);
}

#[test]
fn compress_of_an_encrypted_signed_input_passes_the_flag_to_both_steps() {
    assert_refused_then_written(
        &["compress", "--preset", "low", "--password", PASSWORD],
        true,
    );
}

#[test]
fn clean_refuses_a_signed_input() {
    assert_refused_then_written(&["clean"], false);
}

#[test]
fn split_refuses_a_signed_input() {
    assert_refused_then_written(&["split", "--pages", "1"], false);
}

#[test]
fn encrypt_refuses_a_signed_input() {
    assert_refused_then_written(
        &[
            "encrypt",
            "--owner-password",
            "o",
            "--user-password",
            PASSWORD,
        ],
        false,
    );
}

#[test]
fn decrypt_refuses_a_signed_input() {
    assert_refused_then_written(&["decrypt", "--password", PASSWORD], true);
}

#[test]
fn merge_names_the_input_it_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let signed = append_only_input(dir.path(), false);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let plain = fixtures.join("compressible.pdf");
    let out = dir.path().join("out.pdf");
    let merge = |inputs: [&Path; 2], flags: &[&str]| {
        let mut command = bin();
        command.arg("merge").args(inputs).arg("-o").arg(&out);
        command.args(flags).output().unwrap()
    };

    let refused = merge([&plain, &signed], &[]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(FLAG), "{stderr}");
    assert!(stderr.contains("signed.pdf"), "{stderr}");
    assert!(!out.exists());

    let written = merge([&plain, &signed], &[FLAG]);
    let stderr = String::from_utf8_lossy(&written.stderr);
    assert!(written.status.success(), "{stderr}");
    let pages = |path: &Path| {
        let doc = PdfDocument::open(path).unwrap();
        justpdf_core::page::page_count(&doc).unwrap()
    };
    assert_eq!(pages(&out), pages(&plain) + pages(&signed));
}

#[test]
fn merge_names_an_encrypted_input() {
    let dir = tempfile::tempdir().unwrap();
    let locked = append_only_input(dir.path(), true);
    let output = bin()
        .arg("merge")
        .args([&locked, &locked])
        .arg("-o")
        .arg(dir.path().join("out.pdf"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("signed-enc.pdf: "), "{stderr}");
}
