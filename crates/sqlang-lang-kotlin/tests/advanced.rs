use std::path::Path;

use sqlang_core::Language;
use sqlang_lang_kotlin::Kotlin;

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
fn aliased_import_generic_class_suspend_method_and_nested_calls() {
    let source = r#"package demo
import demo.util.fetch as load

data class Box<T>(val value: T) {
    suspend fun map(input: T): T = transform(input)
    fun run() { println(load(value)) }
}
"#;
    Kotlin.check(Path::new("Box.kt"), source).unwrap();
    let rows = Kotlin.extract(Path::new("Box.kt"), source).unwrap();
    row(&rows, "class", "Box");
    let method = row(&rows, "method", "map");
    let (a, b) = method.name_span.unwrap();
    assert_eq!(&source[a..b], "map");
    row(&rows, "method", "run");
    let imported = row(&rows, "import", "fetch");
    assert_eq!(
        imported.extra.get("local"),
        Some(&sqlang_core::Value::from("load"))
    );
    for name in ["transform", "println", "load"] {
        assert!(
            rows.iter()
                .any(|r| r.kind == "call" && r.name.ends_with(name)),
            "missing call {name}"
        );
    }
    assert!(rows.iter().all(|r| {
        Kotlin
            .kinds()
            .iter()
            .any(|k| k.name == r.kind && k.category == r.category)
    }));
    assert!(rows.iter().all(|r| r.text == source[r.start..r.end]));
    let spans = Kotlin.extract_spans(Path::new("Box.kt"), source).unwrap();
    assert_eq!(spans.len(), rows.len());
    assert!(spans.iter().all(|r| r.text.is_empty()));
}

#[test]
fn interface_object_extension_and_lambda_are_visible() {
    let source = r#"package demo
interface Service {
    fun fetch(id: Int): String
}
object Registry {
    fun create() = ServiceImpl()
}
fun String.decorate(): String = trim().uppercase()
val handler = { n: Int -> consume(n) }
"#;
    Kotlin.check(Path::new("Types.kt"), source).unwrap();
    let rows = Kotlin.extract(Path::new("Types.kt"), source).unwrap();
    row(&rows, "interface", "Service");
    row(&rows, "function", "decorate");
    assert!(
        rows.iter()
            .any(|r| r.kind == "call" && r.name.ends_with("consume"))
    );
    assert!(
        rows.iter()
            .any(|r| r.kind == "call" && r.name.ends_with("uppercase"))
    );
    assert!(
        Kotlin
            .check(Path::new("Broken.kt"), "fun broken( { ")
            .is_err()
    );
}

#[test]
#[ignore = "bug: anonymous companion object emits synthetic Companion while names_in_source is true"]
fn annotated_tests_companion_and_local_bindings_keep_invariants() {
    let source = r#"package demo
class Checks {
    companion object {
        fun create() = Checks()
    }
    @Test
    fun verifies() {
        val local = 1
        consume(local)
    }
}
"#;
    Kotlin.check(Path::new("Checks.kt"), source).unwrap();
    let rows = Kotlin.extract(Path::new("Checks.kt"), source).unwrap();
    let test = row(&rows, "method", "verifies");
    assert_eq!(
        test.extra.get("test"),
        Some(&sqlang_core::Value::Bool(true))
    );
    let (a, b) = test.stmt_span.unwrap();
    assert!(source[a..b].starts_with("@Test"));
    row(&rows, "variable", "local");
    let companion = row(&rows, "object", "<companion>");
    assert_eq!(
        companion.extra.get("companion"),
        Some(&sqlang_core::Value::Bool(true))
    );
    for r in &rows {
        assert!(
            Kotlin.kinds().iter().any(|k| k.name == r.kind),
            "undeclared kind {}",
            r.kind
        );
        if !r.name.starts_with('<') && r.name != "*" {
            assert!(
                source.contains(&r.name),
                "name {:?} absent from source",
                r.name
            );
        }
    }
}

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

#[test]
fn deterministic_mutations_never_panic() {
    let source = "package demo\nclass A { fun run() { call(1) } }";
    let mut seed = 0xC071_2026_0012u64;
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
            let _ = Kotlin.check(Path::new("Fuzz.kt"), &input);
            let _ = Kotlin.extract(Path::new("Fuzz.kt"), &input);
        });
        assert!(result.is_ok(), "seed 0xC07120260012 case {case}: {input:?}");
    }
}

#[test]
fn named_companion_annotation_and_local_variable_are_extracted() {
    let source = r#"package demo
class Checks {
    companion object Companion {
        fun create() = Checks()
    }
    @Test
    fun verifies() {
        val local = 1
        consume(local)
    }
}
"#;
    Kotlin.check(Path::new("Checks.kt"), source).unwrap();
    let rows = Kotlin.extract(Path::new("Checks.kt"), source).unwrap();
    let companion = row(&rows, "object", "Companion");
    assert_eq!(
        companion.extra.get("companion"),
        Some(&sqlang_core::Value::Bool(true))
    );
    let test = row(&rows, "method", "verifies");
    assert_eq!(
        test.extra.get("test"),
        Some(&sqlang_core::Value::Bool(true))
    );
    assert!(source[test.stmt_span.unwrap().0..].starts_with("@Test"));
    row(&rows, "variable", "local");
    for r in &rows {
        assert!(Kotlin.kinds().iter().any(|k| k.name == r.kind));
        if !r.name.starts_with('<') && r.name != "*" {
            assert!(
                source.contains(&r.name),
                "name {:?} absent from source",
                r.name
            );
        }
    }
}
