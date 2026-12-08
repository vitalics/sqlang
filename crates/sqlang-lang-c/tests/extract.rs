use std::path::Path;

use sqlang_core::{Language, Value};
use sqlang_lang_c::C;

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
fn extracts_c_declarations_calls_and_metadata() {
    let source = r#"#include <stdio.h>
#include "util.h"
#define LIMIT 10
#define ADD(a, b) ((a) + (b))
typedef unsigned long size_type;
int declared(int value);
void (*callback)(int);
struct Point { int x, y; };
union Value { int i; float f; };
enum State { READY, DONE };
static int *target(int value) {
    int result = value, other = 2;
    obj.svc.old_name(result);
    return printf("%d", result);
}
void unused(void) {}
"#;
    C.check(Path::new("a.c"), source).unwrap();
    let rows = C.extract(Path::new("a.c"), source).unwrap();
    let function = row(&rows, "function", "target");
    assert_eq!(function.args, [Value::from("int value")]);
    assert_eq!(function.extra.get("returns"), Some(&Value::from("int")));
    let (a, b) = function.name_span.unwrap();
    assert_eq!(&source[a..b], "target");
    row(&rows, "function", "unused");
    row(&rows, "struct", "Point");
    row(&rows, "union", "Value");
    row(&rows, "enum", "State");
    row(&rows, "typeAlias", "size_type");
    assert_eq!(
        row(&rows, "function", "declared").args,
        [Value::from("int value")]
    );
    row(&rows, "variable", "callback");
    row(&rows, "macroDef", "LIMIT");
    assert_eq!(
        row(&rows, "macroDef", "ADD").args,
        [Value::from("a"), Value::from("b")]
    );
    assert_eq!(
        row(&rows, "import", "stdio.h").extra.get("system"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        row(&rows, "field", "x").extra.get("type"),
        Some(&Value::from("int"))
    );
    assert!(row(&rows, "field", "x").stmt_span.is_none());
    assert!(row(&rows, "variable", "result").stmt_span.is_none());
    let call = row(&rows, "call", "obj.svc.old_name");
    assert_eq!(call.extra.get("method"), Some(&Value::from("old_name")));
    let (a, b) = call.name_span.unwrap();
    assert_eq!(&source[a..b], "old_name");
    assert_eq!(
        row(&rows, "call", "printf").args,
        [Value::from("%d"), Value::from("result")]
    );
    assert!(rows.iter().all(|r| r.text == source[r.start..r.end]));
    assert!(rows.iter().all(|r| {
        C.kinds()
            .iter()
            .any(|k| k.name == r.kind && k.category == r.category)
    }));
}

#[test]
fn spans_only_invalid_syntax_and_fuzzed_inputs() {
    let source = "int target(void) { return 1; }\n";
    let rows = C.extract_spans(Path::new("a.c"), source).unwrap();
    assert!(rows.iter().all(|r| r.text.is_empty()));
    assert!(C.check(Path::new("bad.c"), "int broken( {").is_err());

    let mut seed = 0xC202_6001u64;
    for case in 0..256 {
        let mut chars: Vec<char> = source.chars().collect();
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let pos = seed as usize % (chars.len() + 1);
        chars.insert(pos, ['{', '}', '(', ')', ';', '"', 'é'][seed as usize % 7]);
        let input: String = chars.into_iter().collect();
        let result = std::panic::catch_unwind(|| {
            let _ = C.check(Path::new("fuzz.c"), &input);
            let _ = C.extract(Path::new("fuzz.c"), &input);
        });
        assert!(result.is_ok(), "case {case}: {input:?}");
    }
}

#[test]
fn platform_annotation_macros_preserve_function_names() {
    let source = "void * __sized_by_or_null(__size) malloc(size_t __size) __result_use_check __alloc_size(1);\nvoid *_LIBC_SIZE(__n) memcpy(void *dst, const void *src, size_t n);\nint printf(const char * __restrict, ...) __printflike(1, 2);";
    let rows = C.extract(Path::new("sdk.h"), source).unwrap();
    assert_eq!(
        row(&rows, "function", "malloc").args,
        [Value::from("size_t __size")]
    );
    assert_eq!(row(&rows, "function", "memcpy").args.len(), 3);
    assert_eq!(row(&rows, "function", "printf").args.len(), 2);
}
