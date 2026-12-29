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
fn bare_keys_starting_like_floats() {
    let src = r#"
1.2-beta = 1
version.3.10-dev.a = 2

[releases.1.0a]
1.2020-01-01 = 3
"#;
    let p = crate::parser::parse(src);
    assert!(p.errors.is_empty(), "{:#?}", p.errors);

    let dom = p.into_dom();
    let value = |path: &[&str]| {
        path.iter()
            .fold(dom.clone(), |node, key| node.get(*key))
            .as_integer()
            .map(|i| i.value().as_positive())
    };
    assert_eq!(value(&["1", "2-beta"]), Some(Some(1)));
    assert_eq!(value(&["version", "3", "10-dev", "a"]), Some(Some(2)));
    assert_eq!(
        value(&["releases", "1", "0a", "1", "2020-01-01"]),
        Some(Some(3))
    );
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
fn datetime_with_leading_zeros() {
    let src = r#"
token_expires_at = 0001-01-01T00:00:00Z
"#;

    let errors = parse(src).errors;

    assert!(errors.is_empty(), "{:#?}", errors);
}
