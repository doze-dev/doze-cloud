#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn r(t: &str, data: &Value) -> String {
    render(t, data).unwrap()
}

#[test]
fn values_nested_paths_and_no_escaping() {
    let d = json!({"name": "Ann & Bob", "order": {"id": 42, "lines": [{"sku": "tea"}]}, "html": "<b>x</b>"});
    assert_eq!(
        r("Hi {{name}}, order {{ order.id }}", &d),
        "Hi Ann & Bob, order 42"
    );
    assert_eq!(
        r("{{order.lines.0.sku}} {{{html}}} {{html}}", &d),
        "tea <b>x</b> <b>x</b>"
    );
    assert_eq!(r("{{! a comment }}{{!-- {{another}} --}}done", &d), "done");
}

#[test]
fn a_missing_value_stops_the_render_with_ses_s_words() {
    let e = render("Hi {{name}}", &json!({})).unwrap_err();
    assert_eq!(
        e.to_string(),
        "Attribute 'name' is not present in the rendering data."
    );
    assert_eq!(
        render("{{a.b}}", &json!({"a": {}})),
        Err(RenderError::Missing("a.b".into()))
    );
    // A block's argument may be missing: it is false.
    assert_eq!(r("{{#if gone}}y{{else}}n{{/if}}", &json!({})), "n");
}

#[test]
fn if_unless_and_else() {
    let d = json!({"vip": true, "zero": 0, "empty": [], "s": ""});
    assert_eq!(r("{{#if vip}}V{{/if}}{{#unless vip}}U{{/unless}}", &d), "V");
    assert_eq!(
        r(
            "{{#if zero}}a{{else}}b{{/if}}{{#if empty}}c{{else}}d{{/if}}{{#if s}}e{{else}}f{{/if}}",
            &d
        ),
        "bdf"
    );
    assert_eq!(r("{{#unless zero}}u{{else}}x{{/unless}}", &d), "u");
}

#[test]
fn each_over_lists_and_objects_with_its_data() {
    let d = json!({"items": [{"n": "a"}, {"n": "b"}, {"n": "c"}], "by": {"x": 1, "y": 2}, "title": "T", "none": []});
    assert_eq!(
        r(
            "{{#each items}}{{@index}}{{n}}{{#unless @last}},{{/unless}}{{/each}}",
            &d
        ),
        "0a,1b,2c"
    );
    assert_eq!(r("{{#each by}}{{@key}}={{this}};{{/each}}", &d), "x=1;y=2;");
    assert_eq!(r("{{#each items}}{{../title}}{{/each}}", &d), "TTT");
    assert_eq!(r("{{#each none}}x{{else}}empty{{/each}}", &d), "empty");
    assert_eq!(
        r("{{#each items}}{{#if @first}}first {{/if}}{{/each}}", &d),
        "first "
    );
}

#[test]
fn with_and_inline_partials() {
    let d = json!({"user": {"name": "Ann"}, "items": [{"n": 1}, {"n": 2}]});
    assert_eq!(r("{{#with user}}{{name}}{{/with}}", &d), "Ann");
    let t = "{{#* inline \"line\"}}[{{n}}]{{/inline}}{{#each items}}{{> line}}{{/each}}";
    assert_eq!(r(t, &d), "[1][2]");
}

#[test]
fn bad_templates_are_refused_before_they_are_kept() {
    assert!(check("{{#if x}}open").is_err());
    assert!(check("{{/if}}").is_err());
    assert!(check("{{name").is_err());
    assert!(check("{{#lookup x}}{{/lookup}}").is_err());
    assert!(check("{{#if a}}x{{/unless}}").is_err());
    assert!(check("plain text, {{ok}}").is_ok());
    let deep = "{{#if a}}".repeat(100) + &"{{/if}}".repeat(100);
    assert!(check(&deep).is_err());
}
