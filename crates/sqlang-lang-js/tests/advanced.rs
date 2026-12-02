use std::path::Path;

use sqlang_core::{Language, Value};
use sqlang_lang_js::JavaScript;

fn row<'a>(rows: &'a [sqlang_core::CodeNode], kind: &str, name: &str) -> &'a sqlang_core::CodeNode {
    rows.iter()
        .find(|r| r.kind == kind && r.name == name)
        .unwrap_or_else(|| panic!("missing {kind} {name}"))
}

#[test]
fn imports_reexports_and_edit_spans_cover_aliases() {
    let source = r#"import defaultThing, { original as local } from './mod';
import * as tools from './tools';
import { single } from './one';
export { local as publicName };
export { remote as visible } from './remote';
export function make() { return tools.run(local); }
export default class Service {}
"#;
    JavaScript.check(Path::new("sample.ts"), source).unwrap();
    let rows = JavaScript.extract(Path::new("sample.ts"), source).unwrap();
    let imported = row(&rows, "import", "original");
    assert_eq!(imported.extra.get("source"), Some(&Value::from("./mod")));
    assert_eq!(imported.extra.get("local"), Some(&Value::from("local")));
    assert!(
        imported.stmt_span.is_none(),
        "one of multiple specifiers cannot be deleted alone"
    );
    let single = row(&rows, "import", "single");
    let (a, b) = single.stmt_span.unwrap();
    assert_eq!(&source[a..b], "import { single } from './one';");
    assert_eq!(
        row(&rows, "import", "defaultThing").extra.get("default"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        row(&rows, "import", "tools").extra.get("namespace"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        row(&rows, "export", "local").extra.get("exported"),
        Some(&Value::from("publicName"))
    );
    assert_eq!(
        row(&rows, "export", "remote").extra.get("source"),
        Some(&Value::from("./remote"))
    );
    assert_eq!(
        row(&rows, "function", "make")
            .name_span
            .map(|(a, b)| &source[a..b]),
        Some("make")
    );
    let class = row(&rows, "class", "Service");
    let (a, b) = class.stmt_span.unwrap();
    assert_eq!(&source[a..b], "export default class Service {}");
    assert!(
        rows.iter()
            .all(|r| JavaScript.kinds().iter().any(|k| k.name == r.kind))
    );
}

#[test]
fn semantic_checks_and_method_rename_spans() {
    assert!(
        JavaScript
            .check(Path::new("sample.ts"), "let x; let x;")
            .is_err()
    );
    assert!(JavaScript.check(Path::new("sample.ts"), "break;").is_err());
    let source =
        "class Store implements Reader, Writer { static async load() {} }\nstore.client.fetch(1);";
    let rows = JavaScript.extract(Path::new("sample.ts"), source).unwrap();
    let class = row(&rows, "class", "Store");
    assert_eq!(
        class.extra.get("implements"),
        Some(&Value::List(vec![
            Value::from("Reader"),
            Value::from("Writer")
        ]))
    );
    let method = row(&rows, "method", "load");
    let (a, b) = method.stmt_span.unwrap();
    assert!(source[a..b].contains("static async load"));
    let call = row(&rows, "call", "store.client.fetch");
    assert_eq!(call.extra.get("method"), Some(&Value::from("fetch")));
    let (a, b) = call.name_span.unwrap();
    assert_eq!(&source[a..b], "fetch");
}
