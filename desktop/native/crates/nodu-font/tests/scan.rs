// SPDX-License-Identifier: MIT
use nodu_font::scan::scan_source;

fn chars(text: &str) -> String {
    scan_source(text).iter().map(|f| f.ch).collect()
}

#[test]
fn comments_are_ignored() {
    assert_eq!(chars("// 中\n/* 文\n 字 */ x = \"字\";"), "字");
    assert_eq!(chars("/* 未结束的注释 \"中\""), "");
    assert_eq!(
        chars("a = 1; /* x */ b = \"甲\" /* 乙 */ \"丙\"; // \"丁\""),
        "甲丙"
    );
}

#[test]
fn line_splices_extend_comments_and_literals() {
    assert_eq!(chars("// 注释 \\\n \"不收集\"\nx = \"收\";"), "收");
    assert_eq!(chars("x = \"中\\\n文\";"), "中文");
    assert_eq!(chars("x = \"中\\\r\n文\";"), "中文");
}

#[test]
fn escapes_are_decoded() {
    assert_eq!(chars(r#"x = "\"中\"";"#), "中");
    assert_eq!(chars(r#"x = "\xe4\xb8\xad";"#), "中");
    assert_eq!(chars(r#"x = "\344\270\255";"#), "中");
    assert_eq!(chars(r#"x = "\u6587\U0001F600";"#), "文😀");
    assert_eq!(chars(r#"x = "\\中\n\t\?";"#), "中");
    assert_eq!(chars(r#"x = "\xff\xfe";"#), "");
}

#[test]
fn adjacent_literals_join_before_utf8_decoding() {
    assert_eq!(chars("x = \"\\xe4\\xb8\" /* c */\n  \"\\xad\";"), "中");
    assert_eq!(chars("x = \"\\xe4\\xb8\"; y = \"\\xad\";"), "");
}

#[test]
fn wide_and_raw_literals() {
    assert_eq!(chars(r#"x = L"\x4e2d"; y = u"文"; z = U"字";"#), "中文字");
    assert_eq!(
        chars(r#"x = u8"中"; y = R"tag(文 " )" 字)tag"; z = u8R"(甲)";"#),
        "中文字甲"
    );
}

#[test]
fn character_literals() {
    assert_eq!(
        chars("draw('中'); draw(u'文'); draw(L'\\x5b57');"),
        "中文字"
    );
    assert_eq!(
        chars("c = '\"'; s = \"甲\"; t = '\\''; u = \"乙\";"),
        "甲乙"
    );
    assert_eq!(
        chars("n = 1'000'000; s = \"丙\"; m = 0x1'F; t = \"丁\";"),
        "丙丁"
    );
}

#[test]
fn include_names_are_not_literals_but_defines_are() {
    assert_eq!(
        chars("#include \"中文.h\"\n#  include /* x */ \"字.h\"\n#define MSG \"温度\"\n"),
        "温度"
    );
    assert_eq!(chars("x = 1; #include \"中.h\""), "中");
}

#[test]
fn identifiers_and_controls_are_not_collected() {
    assert_eq!(chars("int 温度 = 1; s = \"\\u0085\\uFEFF\u{85}度\";"), "度");
}

#[test]
fn unterminated_literal_stops_at_line_end() {
    let found = scan_source("s = \"中\nint x = '文';\n");
    assert_eq!(
        found.iter().map(|f| (f.ch, f.line)).collect::<Vec<_>>(),
        [('中', 1), ('文', 2)]
    );
}

#[test]
fn bom_crlf_and_line_numbers() {
    let found = scan_source(
        "\u{FEFF}// 头\r\nint a;\r\nchar *s = \"甲\";\r\n/* x\r\n */ char *t = \"\\\r\n乙\";\r\n",
    );
    assert_eq!(
        found.iter().map(|f| (f.ch, f.line)).collect::<Vec<_>>(),
        [('甲', 3), ('乙', 5)]
    );
}

#[test]
fn fixture_source() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ui.c"))
        .unwrap();
    let mut found: Vec<char> = scan_source(&text).iter().map(|f| f.ch).collect();
    found.sort_unstable();
    found.dedup();
    assert_eq!(found.into_iter().collect::<String>(), "°↑中文缺😀");
}
