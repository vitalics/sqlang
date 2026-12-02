//! Cases modeled on shapes found in the local b2broker C# monorepo.
//! Fixtures are synthetic so this suite stays hermetic.

use std::path::Path;

use sqlang_core::{Language, Value};
use sqlang_lang_csharp::CSharp;

#[test]
fn explicit_conversion_two_parameter_indexer_and_attributed_event() {
    let source = "public class Grid {\n [System.Obsolete]\n public event System.EventHandler Changed;\n public int this[int row, int column] { get => row + column; set {} }\n public static explicit operator int(Grid g) => 0;\n}\n";
    CSharp.check(Path::new("Grid.cs"), source).unwrap();
    let rows = CSharp.extract(Path::new("Grid.cs"), source).unwrap();
    let event = rows
        .iter()
        .find(|r| r.kind == "event" && r.name == "Changed")
        .unwrap();
    assert_eq!(
        event.extra.get("type"),
        Some(&Value::from("System.EventHandler"))
    );
    let (a, b) = event.stmt_span.unwrap();
    assert!(source[a..b].starts_with("[System.Obsolete]"));
    let indexer = rows
        .iter()
        .find(|r| r.kind == "indexer" && r.name == "this")
        .unwrap();
    assert_eq!(
        indexer.args,
        [Value::from("int row"), Value::from("int column")]
    );
    let conversion = rows
        .iter()
        .find(|r| r.kind == "operator" && r.name == "explicit operator int")
        .unwrap();
    assert_eq!(conversion.args, [Value::from("Grid g")]);
    assert!(conversion.name_span.is_none());
}

fn row<'a>(rows: &'a [sqlang_core::CodeNode], kind: &str, name: &str) -> &'a sqlang_core::CodeNode {
    rows.iter()
        .find(|r| r.kind == kind && r.name == name)
        .unwrap_or_else(|| panic!("missing {kind} {name}"))
}

#[test]
fn primary_constructor_theory_and_multiline_generic_call_chain() {
    let source = r#"global using Xunit;
using Streams = Demo.Streaming;
namespace Demo.Tests;

[Collection("shared")]
public sealed class StreamTests(Client client) : BaseTests(client)
{
    [Theory]
    [InlineData("BTC")]
    public async Task ReadsAsync(string symbol)
    {
        await using var cursor = client.StreamAsync<Row>(symbol)
            .GetAsyncEnumerator();
        await cursor.MoveNextAsync();
    }
}
"#;
    CSharp.check(Path::new("StreamTests.cs"), source).unwrap();
    let rows = CSharp.extract(Path::new("StreamTests.cs"), source).unwrap();
    let class = row(&rows, "class", "StreamTests");
    assert!(
        matches!(class.extra.get("attributes"), Some(Value::List(v)) if v.contains(&Value::from("Collection")))
    );
    let method = row(&rows, "method", "ReadsAsync");
    assert_eq!(method.extra.get("test"), Some(&Value::Bool(true)));
    assert!(
        matches!(method.extra.get("attributes"), Some(Value::List(v)) if v.contains(&Value::from("Theory")) && v.contains(&Value::from("InlineData")))
    );
    let stream = row(&rows, "call", "client.StreamAsync<Row>");
    assert_eq!(stream.args, [Value::from("symbol")]);
    let enumerator = rows
        .iter()
        .find(|r| {
            r.kind == "call" && r.extra.get("method") == Some(&Value::from("GetAsyncEnumerator"))
        })
        .unwrap();
    assert!(enumerator.name.contains("GetAsyncEnumerator"));
    assert!(enumerator.name.contains("StreamAsync<Row>"));
    assert!(
        rows.iter()
            .any(|r| r.kind == "call" && r.name == "cursor.MoveNextAsync")
    );
}

#[test]
fn records_required_init_properties_and_generic_constraints() {
    let source = r#"namespace Demo.Contracts;
public sealed record Response<T> where T : class
{
    public required T Item { get; init; }
    public required bool HasMore { get; init; }
}
public readonly record struct Key(long Value);
"#;
    CSharp.check(Path::new("Contracts.cs"), source).unwrap();
    let rows = CSharp.extract(Path::new("Contracts.cs"), source).unwrap();
    let response = row(&rows, "record", "Response");
    assert!(!response.generics.is_empty());
    assert!(response.text.contains("where T : class"));
    assert_eq!(
        row(&rows, "property", "Item").extra.get("type"),
        Some(&Value::from("T"))
    );
    assert!(row(&rows, "property", "HasMore").text.contains("required"));
    assert_eq!(row(&rows, "record", "Key").name, "Key");
}

#[test]
fn multiple_declarators_are_individual_rows_and_not_deletable_alone() {
    let source = "class Counters { private int first = 1, second = 2; private int single = 3; }";
    let rows = CSharp.extract(Path::new("Counters.cs"), source).unwrap();
    assert!(row(&rows, "field", "first").stmt_span.is_none());
    assert!(row(&rows, "field", "second").stmt_span.is_none());
    assert!(row(&rows, "field", "single").stmt_span.is_some());
}

#[test]
fn comments_and_strings_do_not_create_call_rows() {
    let source = "class C { void Run() { // Ghost()\n string s = \"Phantom()\"; Real(); } }";
    let rows = CSharp.extract(Path::new("C.cs"), source).unwrap();
    let calls: Vec<_> = rows
        .iter()
        .filter(|r| r.kind == "call")
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(calls, ["Real"]);
}

#[test]
fn async_foreach_switch_expression_and_nested_calls_remain_visible() {
    let source = r#"using System.Threading.Tasks;
class Worker
{
    async Task Run()
    {
        await foreach (var item in source.StreamAsync<Row>())
        {
            var value = item switch
            {
                null => Fallback(),
                _ => Normalize(item),
            };
            await sink.WriteAsync(value);
        }
    }
}"#;
    CSharp.check(Path::new("Worker.cs"), source).unwrap();
    let rows = CSharp.extract(Path::new("Worker.cs"), source).unwrap();
    for name in [
        "source.StreamAsync<Row>",
        "Fallback",
        "Normalize",
        "sink.WriteAsync",
    ] {
        row(&rows, "call", name);
    }
    let method = row(&rows, "method", "Run");
    assert!(method.text.contains("await foreach"));
}

#[test]
fn attributed_method_delete_span_includes_attributes_and_local_function_is_visible() {
    let source = r#"class Tests {
    [Theory]
    [InlineData(1)]
    public void Works(int value) {
        int Twice(int n) => n * 2;
        Consume(Twice(value));
    }
}"#;
    let rows = CSharp.extract(Path::new("Tests.cs"), source).unwrap();
    let method = row(&rows, "method", "Works");
    let (start, end) = method.stmt_span.unwrap();
    let deletion = &source[start..end];
    assert!(deletion.starts_with("[Theory]"));
    assert!(deletion.contains("[InlineData(1)]"));
    assert!(deletion.contains("Consume(Twice(value))"));
    row(&rows, "function", "Twice");
    row(&rows, "call", "Twice");
    row(&rows, "call", "Consume");
}

#[test]
fn remaining_type_kinds_usings_and_literal_arguments() {
    let source = r#"global using static System.Math;
namespace Demo {
    public struct Point { public int X; }
    public enum State { Ready }
    public delegate int Transform(int value);
    public class Runner {
        public void Run() {
            var value = 1;
            Send(true, false, null, 1_000, 1.5, "text");
        }
    }
}"#;
    CSharp.check(Path::new("Kinds.cs"), source).unwrap();
    let rows = CSharp.extract(Path::new("Kinds.cs"), source).unwrap();
    row(&rows, "struct", "Point");
    row(&rows, "enum", "State");
    row(&rows, "delegate", "Transform");
    row(&rows, "field", "X");
    row(&rows, "variable", "value");
    let using = row(&rows, "import", "System.Math");
    assert_eq!(using.extra.get("global"), Some(&Value::Bool(true)));
    assert_eq!(using.extra.get("static"), Some(&Value::Bool(true)));
    let call = row(&rows, "call", "Send");
    assert_eq!(
        call.args,
        [
            Value::Bool(true),
            Value::Bool(false),
            Value::Null,
            Value::Num(1000.0),
            Value::Num(1.5),
            Value::from("text")
        ]
    );
}
