use crate::parser::parse;

mod generated {
    mod invalid;
}

mod formatter;

#[test]
fn time_in_arrays() {
    let src = r#"
    a = [00:00:01, 02:03:04]
    "#;

    let errors = parse(src).errors;

    assert!(errors.is_empty(), "{:#?}", errors);
}

#[test]
fn comments_after_tables() {
    let src = r#"
[[array]] # foo
[table] # foo
"#;
    let errors = parse(src).errors;

    assert!(errors.is_empty(), "{:#?}", errors);
}

#[test]
fn dates_in_table_keys() {
    let src = r#"
[2024-01-01]
2024-01-01 = true

[[2024-01-02]]
2024-01-01 = true
"#;
    let errors = parse(src).errors;

    assert!(errors.is_empty(), "{:#?}", errors);
}

#[test]
fn inline_table_with_linebreaks_and_trailing_comma() {
    let src = r#"
cooldowns = { 
    foo = "foo",
    bar = "bar",
}
"#;
    let errors = parse(src).errors;

    assert!(errors.is_empty(), "{:#?}", errors);
}

#[test]
fn get_matches_table_key() {
    let src = r#"
name1 = "v"
other = "v2"
"#;

    let root = parse(src).into_dom();

    let matched: Vec<String> = root
        .get_matches("na*")
        .unwrap()
        .map(|(k, _)| match k {
            crate::dom::KeyOrIndex::Key(key) => key.value().to_string(),
            crate::dom::KeyOrIndex::Index(idx) => idx.to_string(),
        })
        .collect();

    assert_eq!(matched, vec!["name1"]);
}

#[test]
fn super_table_header_allowed_once() {
    // A table created implicitly by a sub-table header may still be
    // explicitly defined (TOML 1.0 allows super-tables to be defined
    // after their sub-tables).
    let src = "[a.b]\n[a]\n";
    let dom = parse(src).into_dom();
    let errors: Vec<_> = dom
        .validate()
        .err()
        .map(|e| e.collect())
        .unwrap_or_default();
    assert!(errors.is_empty(), "{:#?}", errors);
}

#[test]
fn super_table_header_rejected_when_repeated() {
    // ...but only once: a second explicit header must conflict, even
    // though the table first came into existence implicitly.
    for src in [
        "[a.b]\n[a]\n[a]\n",
        "[a.b]\n[a.c]\n[a]\n[a]\n",
        "[dependencies.foo]\nversion = \"0.16\"\n\n[dependencies]\nlibc = \"0.2\"\n\n[dependencies]\nrand = \"0.3.14\"\n",
    ] {
        let dom = parse(src).into_dom();
        assert!(dom.validate().is_err(), "expected errors for {src:?}");
    }
}

#[test]
fn headers_after_explicit_super_table_definition() {
    // Defining a super-table explicitly must not change how later
    // headers are resolved: walking through it for intermediate
    // segments stays legal, while repeating an already-defined
    // sub-table keeps failing.
    for valid in [
        "[a.b]\n[a]\n[a.c]\n",
        "[a.b]\n[a]\n[a.b.c]\n",
        "[a.b]\n[a]\nx=1\n[a.c]\ny=2\n",
        "[a.b.c]\n[a.b]\n[a.b.d]\n",
    ] {
        let dom = parse(valid).into_dom();
        assert!(dom.validate().is_ok(), "expected no errors for {valid:?}");
    }
    let invalid = "[a.b]\n[a]\n[a.b]\n";
    let dom = parse(invalid).into_dom();
    assert!(dom.validate().is_err(), "expected errors for {invalid:?}");
}

#[test]
fn explicit_table_header_still_rejected_when_repeated() {
    let src = "[a]\n[a]\n";
    let dom = parse(src).into_dom();
    assert!(dom.validate().is_err(), "expected errors for {src:?}");
}

#[test]
fn datetime_with_leading_zeros() {
    let src = r#"
token_expires_at = 0001-01-01T00:00:00Z
"#;

    let errors = parse(src).errors;

    assert!(errors.is_empty(), "{:#?}", errors);
}
