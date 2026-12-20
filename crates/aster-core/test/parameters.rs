use super::*;

#[test]
fn placeholders_share_fields_across_steps_and_substitute_once() {
    let mut form = Form::new(Some(1), Invocation::Macro(vec!["{{dir:/tmp}} {{name}}".into(), "{{dir}} {{name:test}}".into()]));
    assert_eq!(form.fields, [("dir".to_owned(), "/tmp".to_owned()), ("name".to_owned(), String::new())]);
    form.edit("{{name}}");
    form.active = 1;
    form.edit("target");
    assert_eq!(Form::expand("cd {{dir}} && run {{name}} {{ }}", &form.values()), "cd {{name}} && run target {{ }}");
}

#[test]
fn foreign_templates_stay_literal_and_identifier_defaults_expand() {
    let text = "{{.Name}} {{ json . }} {{name:x}} {{name}} {{1x}} {{ name }}";
    let form = Form::new(None, Invocation::Paste { text: text.into(), run: false });
    assert_eq!(form.fields, [("name".to_owned(), "x".to_owned())]);
    assert_eq!(Form::expand(text, &form.values()), "{{.Name}} {{ json . }} x x {{1x}} {{ name }}");
}

#[test]
fn malformed_prefix_scans_linearly_and_keeps_inner_field() {
    let text = "{{".repeat(8192) + "x:ёж:42}} {{a.{{_z-1}} {{x:last}} {{unfinished:";
    SCANNED.set(0);
    let fields = placeholders(&text).map(|(_, name, value)| (name, value)).collect::<Vec<_>>();
    assert_eq!(fields, [("x", "ёж:42"), ("_z-1", ""), ("x", "last")]);
    assert!(SCANNED.get() <= 2 * text.len());
}
