use std::path::Path;

use sqlang_core::{Language, Value};
use sqlang_lang_java::Java;

fn row<'a>(rows: &'a [sqlang_core::CodeNode], kind: &str, name: &str) -> &'a sqlang_core::CodeNode {
    rows.iter()
        .find(|r| r.kind == kind && r.name == name)
        .unwrap_or_else(|| {
            panic!(
                "missing {kind} {name}; got {:?}",
                rows.iter()
                    .map(|r| (r.kind, r.name.as_str()))
                    .collect::<Vec<_>>()
            )
        })
}

#[test]
fn nested_generic_types_methods_imports_and_calls() {
    let source = r#"package demo;
import java.util.List;
import static java.util.Collections.emptyList;

public class Outer<T> {
    private final List<T> values;
    public Outer(List<T> values) { this.values = values; }
    @Deprecated
    public <R> R map(T input) { return convert(input); }
    class Inner {
        void run() { sink(map(null)); }
    }
}
"#;
    Java.check(Path::new("Outer.java"), source).unwrap();
    let rows = Java.extract(Path::new("Outer.java"), source).unwrap();
    row(&rows, "class", "Outer");
    row(&rows, "class", "Inner");
    let method = row(&rows, "method", "map");
    let (a, b) = method.name_span.unwrap();
    assert_eq!(&source[a..b], "map");
    row(&rows, "method", "run");
    assert!(rows.iter().filter(|r| r.kind == "import").count() == 2);
    for name in ["convert", "sink", "map"] {
        assert!(
            rows.iter()
                .any(|r| r.kind == "call" && r.name.ends_with(name)),
            "missing call {name}"
        );
    }
    assert!(rows.iter().all(|r| {
        Java.kinds()
            .iter()
            .any(|k| k.name == r.kind && k.category == r.category)
    }));
    assert!(rows.iter().all(|r| r.text == source[r.start..r.end]));
    let spans = Java.extract_spans(Path::new("Outer.java"), source).unwrap();
    assert_eq!(spans.len(), rows.len());
    assert!(spans.iter().all(|r| r.text.is_empty()));
}

#[test]
fn declarations_and_invalid_syntax() {
    let source = r#"package demo;
interface Service { void fetch(); }
record Pair(int left, int right) {}
enum State { READY, DONE }
@interface Marker { String value(); }
"#;
    Java.check(Path::new("Types.java"), source).unwrap();
    let rows = Java.extract(Path::new("Types.java"), source).unwrap();
    row(&rows, "interface", "Service");
    row(&rows, "record", "Pair");
    row(&rows, "enum", "State");
    assert!(
        Java.check(Path::new("Broken.java"), "class Broken { void run( }")
            .is_err()
    );
}

#[test]
fn test_annotations_literal_calls_and_safe_delete_spans() {
    let source = r#"import static java.util.Collections.*;
class Checks {
    int first, second;
    int only;
    @Test
    void testValues() { verify(true, false, null, 42); }
}
"#;
    Java.check(Path::new("Checks.java"), source).unwrap();
    let rows = Java.extract(Path::new("Checks.java"), source).unwrap();
    let test = row(&rows, "method", "testValues");
    assert_eq!(test.extra.get("test"), Some(&Value::Bool(true)));
    let (a, b) = test.stmt_span.unwrap();
    assert!(source[a..b].starts_with("@Test"));
    assert!(row(&rows, "field", "first").stmt_span.is_none());
    assert!(row(&rows, "field", "second").stmt_span.is_none());
    let (a, b) = row(&rows, "field", "only").stmt_span.unwrap();
    assert_eq!(&source[a..b], "int only;");
    let call = row(&rows, "call", "verify");
    assert_eq!(
        call.args,
        [
            Value::Bool(true),
            Value::Bool(false),
            Value::Null,
            Value::Num(42.0)
        ]
    );
    let (a, b) = call.name_span.unwrap();
    assert_eq!(&source[a..b], "verify");
    let imp = row(&rows, "import", "*");
    assert_eq!(imp.extra.get("static"), Some(&Value::Bool(true)));
}

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

#[test]
fn deterministic_mutations_never_panic() {
    let source = "package demo; class A { void run() { call(1); } }";
    let mut seed = 0x1A7A_2026_0012u64;
    for case in 0..512 {
        let mut chars: Vec<char> = source.chars().collect();
        let pos = (next(&mut seed) as usize) % (chars.len() + 1);
        let token = ['{', '}', '(', ')', ';', '"', 'é', '\n'][(next(&mut seed) % 8) as usize];
        if next(&mut seed).is_multiple_of(2) && pos < chars.len() {
            chars[pos] = token;
        } else {
            chars.insert(pos, token);
        }
        let input: String = chars.into_iter().collect();
        let result = std::panic::catch_unwind(|| {
            let _ = Java.check(Path::new("Fuzz.java"), &input);
            let _ = Java.extract(Path::new("Fuzz.java"), &input);
        });
        assert!(result.is_ok(), "seed 0x1A7A20260012 case {case}: {input:?}");
    }
}

#[test]
fn inheritance_generic_invocation_constructor_and_lambda_metadata() {
    let source = r#"package demo;
import java.util.function.Function;
interface First {}
interface Second extends First {}
class Base {}
class Derived<T> extends Base implements First, Second {
    @Deprecated
    public Derived() {}
    @Deprecated
    public <R> R convert(T value) {
        Function<T, T> identity = x -> x;
        new Base();
        this.<String>accept("ok");
        return null;
    }
    <U> void accept(U input) {}
}
"#;
    Java.check(Path::new("Derived.java"), source).unwrap();
    let rows = Java.extract(Path::new("Derived.java"), source).unwrap();
    let derived = row(&rows, "class", "Derived");
    assert_eq!(derived.extra.get("extends"), Some(&Value::from("Base")));
    assert_eq!(derived.generics, ["T"]);
    assert!(derived.extra.contains_key("implements"));
    let second = row(&rows, "interface", "Second");
    assert!(second.extra.contains_key("extends"));
    let convert = row(&rows, "method", "convert");
    assert_eq!(convert.generics, ["R"]);
    assert!(convert.extra.contains_key("annotations"));
    row(&rows, "constructor", "Derived");
    row(&rows, "new", "Base");
    assert!(rows.iter().any(|r| r.kind == "lambda"));
    assert!(
        rows.iter()
            .any(|r| r.kind == "variable" && r.name == "identity")
    );
    let accept = rows
        .iter()
        .find(|r| r.kind == "call" && r.name.ends_with("accept"))
        .unwrap();
    assert_eq!(accept.generics, ["String"]);
}
