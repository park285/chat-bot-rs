use super::super::{Error, Format};
use super::{content, error_text, prepared, try_prepare};

fn normalized(source: &str) -> String {
    content(&prepared(Format::Csv, "r.csv", "", source))
}

#[test]
fn spreadsheet_formulas_are_escaped() {
    assert_eq!(
        normalized(
            "name,value\nformula,=1+1\ncommand,@SUM(A1:A2)\nnegative,-42\nobscured,\u{feff}=2+2\ntext,safe\n"
        ),
        "name,value\nformula,'=1+1\ncommand,'@SUM(A1:A2)\nnegative,'-42\nobscured,'\u{feff}=2+2\ntext,safe\n"
    );
    assert_eq!(
        normalized(" =1,\u{3000}@2,\u{200b}+3,'=4,=\n"),
        "' =1,'\u{3000}@2,'\u{200b}+3,'=4,'=\n"
    );
}

#[test]
fn quoting_and_line_endings_follow_the_csv_writer_rules() {
    assert_eq!(
        normalized(
            "\"a \"\"q\"\"\",b\r\n\" lead\",\\.\r\n\"multi\r\nline\",\"cr\rx\"\r\n\r\n,,\n\"\",x\r"
        ),
        "\"a \"\"q\"\"\",b\n\" lead\",\"\\.\"\n\"multi\nline\",\"cr\rx\"\n,,\n,x\n"
    );
}

#[test]
fn parse_errors_report_line_and_column() {
    let prefix = "prepare artifact content: normalize CSV artifact: parse CSV: ";
    let quoted = "extraneous or missing \" in quoted-field";
    assert_eq!(
        [
            "a,b\"c\n",
            "a,\"b\nc",
            "a,\"b\"x,c\n",
            "x\n\"ok\"\n\"y\n\nz\"q\n",
        ]
        .map(|source| error_text(try_prepare(Format::Csv, "r.csv", "", source))),
        [
            format!("{prefix}parse error on line 1, column 4: bare \" in non-quoted-field"),
            format!("{prefix}record on line 1; parse error on line 2, column 2: {quoted}"),
            format!("{prefix}parse error on line 1, column 5: {quoted}"),
            format!("{prefix}record on line 3; parse error on line 5, column 2: {quoted}"),
        ]
    );
}

#[test]
fn row_and_column_limits_are_enforced() {
    let rows = "a\n".repeat(5001);
    let wide = format!("x\n{}\n", vec!["c"; 101].join(","));
    let widest = format!("x\n{}\n", vec!["c"; 100].join(","));
    assert_eq!(
        [
            try_prepare(Format::Csv, "r.csv", "", "\n\n\r\n").err(),
            try_prepare(Format::Csv, "r.csv", "", &rows).err(),
            try_prepare(Format::Csv, "r.csv", "", &wide).err(),
            try_prepare(Format::Csv, "r.csv", "", &widest).err(),
        ],
        [
            Some(Error::CsvEmpty),
            Some(Error::CsvTooManyRows),
            Some(Error::CsvTooManyColumns(1)),
            None,
        ]
    );
}
