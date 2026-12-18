use super::super::{Error, FileNameError, Format, MAX_SOURCE_BYTES, MAX_STORED_BYTES, restore};
use super::{error_text, prepared, try_prepare};

type Expected = (Format, &'static str, &'static str);
type Case = (Format, &'static str, &'static str, Expected);

fn metadata(format: Format, file_name: &str, language: &str) -> (Format, String, &'static str) {
    let prepared = prepared(format, file_name, language, "source");
    (
        prepared.format(),
        prepared.file_name().to_owned(),
        prepared.content_type(),
    )
}

fn assert_metadata(cases: &[Case]) {
    for (format, file_name, language, (want_format, want_name, want_type)) in cases {
        assert_eq!(
            metadata(*format, file_name, language),
            (*want_format, (*want_name).to_owned(), *want_type),
            "{format} {file_name:?} {language:?}"
        );
    }
}

#[test]
fn code_uses_allowlisted_language_contract() {
    assert_metadata(&[(
        Format::Code,
        "hello.go",
        "go",
        (Format::Code, "hello.go", "text/x-go"),
    )]);
}

#[test]
fn bidi_file_name_spoofing_falls_back_to_safe_name() {
    assert_metadata(&[(
        Format::Code,
        "report\u{202e}txt.sh",
        "bash",
        (Format::Code, "artifact.sh", "text/x-shellscript"),
    )]);
}

#[test]
fn generated_metadata_is_canonicalized() {
    assert_metadata(&[
        (
            Format::Code,
            "guide.markdown",
            "markdown",
            (Format::Code, "guide.md", "text/markdown"),
        ),
        (
            Format::Code,
            "main.py",
            "go",
            (Format::Code, "main.go", "text/x-go"),
        ),
        (
            Format::Html,
            "report.svg",
            "javascript",
            (Format::Html, "report.html", "text/html"),
        ),
        (
            Format::Txt,
            "../secret.exe",
            "",
            (Format::Txt, "artifact.txt", "text/plain"),
        ),
        (
            Format::Code,
            "script.py",
            "",
            (Format::Code, "script.py", "text/x-python"),
        ),
        (
            Format::Code,
            "program.bf",
            "brainfuck",
            (Format::Txt, "program.txt", "text/plain"),
        ),
        (
            Format::Code,
            "",
            "",
            (Format::Txt, "artifact.txt", "text/plain"),
        ),
    ]);
}

#[test]
fn case_folding_rules_are_kept() {
    assert_metadata(&[
        (
            Format::Code,
            "x.\u{17f}h",
            "bash",
            (Format::Code, "x.\u{17f}h", "text/x-shellscript"),
        ),
        (
            Format::Code,
            "x.py",
            "JAVASCR\u{130}PT",
            (Format::Code, "x.js", "text/javascript"),
        ),
        (
            Format::Code,
            " noext ",
            "\u{212a}otlin",
            (Format::Txt, "noext.txt", "text/plain"),
        ),
        (
            Format::Html,
            "x.HTML",
            "go",
            (Format::Html, "x.HTML", "text/html"),
        ),
        (Format::Txt, "a. ", "", (Format::Txt, "a.txt", "text/plain")),
        (
            Format::Txt,
            "x.tar.gz",
            "",
            (Format::Txt, "x.tar.txt", "text/plain"),
        ),
        (
            Format::Code,
            "a/b.rs",
            "",
            (Format::Code, "artifact.rs", "text/x-rust"),
        ),
        (
            Format::Txt,
            "x\u{85}.txt",
            "",
            (Format::Txt, "artifact.txt", "text/plain"),
        ),
    ]);
}

#[test]
fn every_code_language_gets_its_extension() {
    let languages = [
        ("bash", ".sh"),
        ("c", ".c"),
        ("cpp", ".cpp"),
        ("csharp", ".cs"),
        ("go", ".go"),
        ("java", ".java"),
        ("javascript", ".js"),
        ("json", ".json"),
        ("markdown", ".md"),
        ("python", ".py"),
        ("rust", ".rs"),
        ("sql", ".sql"),
        ("typescript", ".ts"),
        ("yaml", ".yaml"),
    ];
    for (language, extension) in languages {
        let (format, name, _) = metadata(Format::Code, "source.wrong", language);
        assert_eq!((format, name), (Format::Code, format!("source{extension}")));
    }
}

#[test]
fn unsafe_generated_file_names_fall_back() {
    let long = format!("{}.txt", "a".repeat(181));
    let names = [
        "",
        ".",
        "..",
        "../secret.txt",
        "folder\\secret.txt",
        "quote\".txt",
        "semi;.txt",
        "line\nbreak.txt",
        long.as_str(),
    ];
    for name in names {
        assert_eq!(
            metadata(Format::Txt, name, "").1,
            "artifact.txt",
            "{name:?}"
        );
    }
    let multibyte = format!("{}.txt", "\u{d55c}".repeat(59));
    assert_eq!(metadata(Format::Csv, &multibyte, "").1, "artifact.csv");
}

#[test]
fn unsafe_content_and_formats_are_rejected() {
    let oversized = "x".repeat(MAX_SOURCE_BYTES + 1);
    assert_eq!(
        [
            error_text(try_prepare(Format::Csv, "x.csv", "", "\"unterminated")),
            error_text(try_prepare(Format::Txt, "x.txt", "", "a\0b")),
            error_text(try_prepare(Format::Txt, "x.txt", "", &oversized)),
            error_text(try_prepare(Format::Txt, "x.txt", "", "")),
        ],
        [
            "prepare artifact content: normalize CSV artifact: parse CSV: parse error on line 1, column 14: extraneous or missing \" in quoted-field".to_owned(),
            "validate artifact source: content must not contain NUL".to_owned(),
            "validate artifact source: content is too large: 131073 bytes exceeds 131072".to_owned(),
            "validate artifact source: content is required".to_owned(),
        ]
    );
    assert_eq!(
        "pdf".parse::<Format>(),
        Err(Error::UnsupportedFormat("pdf".to_owned()))
    );
    assert_eq!("code".parse::<Format>().map(Format::as_str), Ok("code"));
}

#[test]
fn restore_validates_persisted_contract() {
    let source = b"package main\n";
    let restored = restore(Format::Code, " main.go ", "text/x-go", source);
    assert_eq!(
        restored.map(|prepared| (prepared.file_name().to_owned(), prepared.content().to_vec())),
        Ok(("main.go".to_owned(), source.to_vec()))
    );
    let oversized = vec![b'x'; MAX_STORED_BYTES + 1];
    assert_eq!(
        [
            restore(Format::Code, "main.go", "text/plain", source).err(),
            restore(Format::Txt, "../secret.txt", "text/plain", b"secret").err(),
            restore(Format::Txt, "report.svg", "text/plain", b"report").err(),
            restore(Format::Code, "main.kt", "text/plain", source).err(),
            restore(Format::Txt, "x.txt", "text/plain", &oversized).err(),
            restore(Format::Txt, "x.txt", "text/plain", b"a\0b").err(),
            restore(Format::Txt, "x.txt", "text/plain", &[0xff]).err(),
        ],
        [
            Some(Error::ContentType {
                got: "text/plain".to_owned(),
                want: "text/x-go",
            }),
            Some(Error::FileName(FileNameError::ForbiddenCharacter)),
            Some(Error::FileName(FileNameError::Extension(".txt"))),
            Some(Error::UnsupportedCodeLanguage),
            Some(Error::ContentLength(MAX_STORED_BYTES + 1)),
            Some(Error::Binary),
            Some(Error::Binary),
        ]
    );
}

#[test]
fn restore_error_messages_are_stable() {
    assert_eq!(
        [
            restore(Format::Txt, "report.svg", "text/plain", b"r")
                .map_err(|error| error.to_string()),
            restore(Format::Txt, "", "text/plain", b"r").map_err(|error| error.to_string()),
        ]
        .map(Result::err),
        [
            Some("restore artifact file name: file name extension must be \".txt\"".to_owned()),
            Some(
                "restore artifact file name: validate file name shape: file name is required"
                    .to_owned()
            ),
        ]
    );
}
