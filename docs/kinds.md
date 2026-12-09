# Categories and kinds

Languages differ: TypeScript has `interface`, Rust has `struct` and `trait`, Go has no classes. SQL-lang uses two levels:

| Level | Owned by | Set | Field |
|---|---|---|---|
| **Category** | core | fixed: `call`, `function`, `type`, `variable`, `module` | `category` |
| **Kind** | each language backend | open: `class`, `struct`, `interface`, `trait`, `method`, ... | `kind` |

Every kind belongs to exactly one category.

## In queries

```sql
SELECT type FROM '*'          -- classes, structs, interfaces, enums... in every language
SELECT struct FROM '*'        -- only structs (Rust, Go, C#); TS files yield no rows*
SELECT * AS x FROM '*.ts' WHERE x.category = 'type' AND x.kind != 'class'
```

- An entity is resolved as a **category first**, then as a kind. `function` is the category, so it also matches `method` and `arrow`.
- A kind no registered language declares is an error that lists the known kinds. \*`SELECT struct` is an error in a build with none of the Rust, Go, C#, C, or C++ backends enabled.
- A kind that only some languages have matches nothing in the others. That is not an error.
- `functionDefinition` = `call` + `function` categories. `*` = all categories.

## Categories

| Category | Contains |
|---|---|
| `call` | Invocations: function and method calls, macro calls |
| `function` | Callable definitions: functions, methods, lambdas, closures, constructors |
| `type` | Type definitions: class, struct, interface, trait, enum, union, record, type alias |
| `variable` | Bindings: variables, constants, statics |
| `module` | Scopes that group code: module, namespace, package, `impl` block |
| `import` | Links between files: one row per imported binding or export specifier. In every language `name` is what is imported (`getUser`, `util`, `System.IO`) and `extra.local` is the alias (`gu`, `h`, `IO`) |

## Kinds by language

✅ = implemented. The table shows the shared naming convention, so that
`SELECT struct` means the same thing everywhere. C adds `struct`, `union`,
`enum`, `typedef`, macro and include rows; C++ adds constructors, destructors,
operators, lambdas and namespaces as detailed below. Dockerfile has `stage`
(module), `variable` (ARG/ENV), and `instruction` (call) kinds.

| Kind | Category | JS / TS ✅ | Rust ✅ | Go ✅ | C# ✅ | Java ✅ | Python ✅ |
|---|---|---|---|---|---|---|---|
| `call` | call | `f()` | `f()` | `f()` | `F()` | `f()` | `f()` |
| `macro` | call | | `m!()` | | | | |
| `function` | function | `function f` | `fn` | `func` | local function | | `def` |
| `method` | function | class / object method | `fn` in `impl` | `func (r T)` | method | method | `def` in class |
| `arrow` | function | `() => {}` | | | | | |
| `lambda` | function | | | `func` literal | `x => ...` | `x -> ...` | `lambda` |
| `closure` | function | | `\|x\| ...` | | | | |
| `constructor` | function | | | | ctor | ctor | |
| `class` | type | `class` | | | `class` | `class` | `class` |
| `struct` | type | | `struct` | `struct` | `struct` | | |
| `interface` | type | `interface` | | `interface` | `interface` | `interface` | |
| `trait` | type | | `trait` | | | | |
| `closure` (Rust) | function | | `\|x\| ..` | | | | |
| `enum` | type | `enum` | `enum` | | `enum` | `enum` | |
| `union` | type | | `union` | | | | |
| `record` | type | | | | `record` | `record` | |
| `typeAlias` | type | `type X =` | `type X =` | `type X =` | `using X =` | | `type X =` |
| `definedType` (Go) | type | | | `type X int` | | | |
| `property` (C#) | variable | | | | `int X { get; }` | | |
| `event` (C#) | variable | | | | `event EventHandler E` | | |
| `indexer` (C#) | function | | | | `this[int i]`, name `this` | | |
| `operator` (C#) | function | | | | `operator +`, `implicit operator T` | | |
| `destructor` (C#) | function | | | | `~T()` | | |
| `macroDef` (Rust) | function | | `macro_rules! m`, args = rule patterns | | | | |
| `delegate` (C#) | type | | | | `delegate void F()` | | |
| `variable` | variable | `const` / `let` / `var` | `let` | `var`, `:=` | local | local | assignment |
| `constant` | variable | | `const` | `const` | `const` | | |
| `static` | variable | | `static` | | | | |
| `field` | variable | class property | struct field | struct field | field | field | |
| `module` | module | `declare module 'x'` | `mod` | | | | module file |
| `namespace` | module | `namespace` | | | `namespace` | | |
| `package` | module | | | `package` | | `package` | |
| `import` | import | `import { a } from 'x'` (per binding) | `use a::b` | `import "x"` | `using X` | `import x.Y` | `import x`, `from x import y` |
| `export` | import | `export { a } [from 'x']` | `pub use` | | | | |
| `impl` | module | | `impl` | | | | |

Conventions:

- Use an existing kind name when the concept matches, even if the language spells it differently (Go `func (r T) M()` → `method`).
- Add a new kind only for a concept that has no equivalent (`trait`, `macro`).
- Kind names are camelCase, singular.

## Generics

`generics` is a list of strings with the source text of each parameter, so constraints and defaults are kept:

| Source | `generics` |
|---|---|
| `interface Repo<T, K extends keyof T = keyof T>` | `["T", "K extends keyof T = keyof T"]` |
| `fn map<T: Clone, 'a>(...)` (Rust) | `["T: Clone", "'a"]` |
| `func Map[K comparable, V any]` (Go) | `["K comparable", "V any"]` |
| `useState<string \| null>(null)` (call) | `["string \| null"]`: type **arguments** on calls |

```sql
SELECT type AS t (name, generics) FROM '*.ts' WHERE t.generics.length > 0
SELECT * AS x FROM '*.ts' WHERE x.generics[0] LIKE '% extends %'
```

Empty `generics` is omitted from output.

## JavaScript / TypeScript specifics

`field` covers class property definitions, including `readonly`, `static`, `accessor`, `#private`, decorators, and TS `declare` fields. `extra.static`, `extra.readonly`, and `extra.private` are booleans; `extra.type` contains the annotation text when present. `name_span` covers only the property key and `stmt_span` the complete member.

## Rust specifics

| Field | On | Meaning |
|---|---|---|
| `extra.attributes` | items | `["#[test]", "#[derive(Debug)]"]` |
| `extra.test` | `function` | Has a test attribute (`#[test]`, `#[tokio::test]`, ...) |
| `extra.visibility` | items | `pub`, `pub(crate)` |
| `extra.async` / `unsafe` / `const` / `extern` | `function`, `method` | Function modifiers |
| `extra.returns` | `function`, `method` | Return type text |
| `extra.trait` | `impl` | Implemented trait; `name` is the self type |
| `extra.method` | `call` | Last path / field segment: `get` for `self.cache.get(k)` |
| `extra.inMacro` | `call` | Recovered from a macro's tokens (`assert_eq!(f(1), 2)`) |
| `extra.path` / `extra.local` | `import`, `export` | Full `use` path / `as` alias |

`DELETE` on an item removes its attributes too. `use a::{b, c}` gives one row per name; only a single-name `use` is deletable as a whole.

## Go specifics

| Field | On | Meaning |
|---|---|---|
| `extra.receiver` | `method` | `(u *User)` |
| `extra.returns` | `function`, `method` | Result list text |
| `extra.exported` | functions, types | Name starts with an upper-case letter |
| `extra.test` | `function` | `TestX` / `BenchmarkX` / `FuzzX` / `ExampleX` in `*_test.go` |
| `extra.method` | `call` | Selector field: `Println` in `fmt.Println(x)` |
| `extra.path` | `import` | Import path; `name` is the last path segment, `extra.local` the alias |
| `extra.struct` / `extra.type` / `extra.tag` | `field` | Owning struct, field type, struct tag (`json:"name"`) |
| `extra.interface` | `method` | Owning interface, for interface method declarations |

`G[int](x)` parses as a conversion to a generic type in Go's grammar; it is reported as a `call` because that is what it almost always is. `string(x)` and other conversions show up as calls too.

## C# specifics

| Field | On | Meaning |
|---|---|---|
| `extra.modifiers` | declarations | `["public", "static", "async"]` |
| `extra.attributes` | declarations | Attribute names without the `Attribute` suffix: `["Fact"]` |
| `extra.test` | methods | `[Fact]`, `[Theory]`, `[Test]`, `[TestCase]`, `[TestMethod]`, `[DataTestMethod]` |
| `extra.base` | types | Base class and interfaces |
| `extra.type` | members | Return / field / property type |
| `extra.method` | `call` | Last name: `WriteLine` in `Console.WriteLine(x)` |
| `extra.path` / `extra.global` / `extra.static` | `import` | `using` target and flags |

Attributes are part of a declaration's span, so DELETE removes `[Fact]` together with the method.

## Python specifics

| Field | On | Meaning |
|---|---|---|
| `extra.decorators` | `function`, `method`, `class` | Without `@`: `["pytest.mark.slow", "app.get(\"/u\")"]` |
| `extra.async` | `function`, `method` | `async def` |
| `extra.returns` | `function`, `method` | Return annotation |
| `extra.extends` | `class` | Base classes (keyword arguments such as `metaclass=` are left out) |
| `extra.test` | `function`, `method` | Name starts with `test` (pytest, unittest) |
| `extra.method` | `call` | Attribute name: `get` in `client.get(url)` |
| `extra.local` / `extra.module` / `extra.from` | `import` | Alias, `from` module, `from`-import flag |

DELETE on a decorated definition removes its decorators too.

## Java specifics

Kinds: `call`, `new` (object creation), `method`, `constructor`, `lambda`, `class`, `interface`, `enum`, `record`, `annotationType` (`@interface`), `field`, `variable`, `package`, `import`.

| Field | On | Meaning |
|---|---|---|
| `extra.annotations` | declarations | Names without `@` and package: `["Test", "Service"]` |
| `extra.test` | methods | `@Test`, `@ParameterizedTest`, `@RepeatedTest`, `@TestFactory`, `@TestTemplate` |
| `extra.modifiers` | declarations | `["public", "static", "final"]` |
| `extra.extends` / `extra.implements` | types | Superclass; interfaces (for an interface: `extends` list) |
| `extra.type` | members | Return / field type |
| `extra.method` | `call` | Method name: `println` in `System.out.println(x)` |
| `extra.path` / `extra.static` | `import` | Full name (`java.io.*` for wildcards), `import static` |

## Kotlin specifics

Kinds: `call`, `function` (top level / local), `method` (in a class, object or interface body), `constructor` (secondary), `lambda`, `class`, `interface`, `enum`, `object` (also companion objects, `extra.companion`; an unnamed one is `<companion>`, since `Companion` is not in the source), `typeAlias`, `property` (class / file `val` / `var`), `variable` (local), `package`, `import`.

| Field | On | Meaning |
|---|---|---|
| `extra.annotations` / `extra.test` | declarations | Annotation names; `@Test` and friends |
| `extra.modifiers` | declarations | `["data"]`, `["suspend"]`, `["private"]`, ... |
| `extra.suspend` | functions | `suspend fun` |
| `extra.returns` | functions | Declared return type |
| `extra.extends` | types | Delegation specifiers: `["Base()", "AutoCloseable"]` |
| `extra.mutable` / `extra.type` | properties | `var`; declared type |
| `extra.method` | `call` | Last navigation segment: `find` in `repo.find(id)` |
| `extra.path` / `extra.local` | `import` | Full name; `as` alias |

Constructor calls are `call` rows in Kotlin (`User(id)`): the language has no `new`.

## C specifics

Kinds: `call`, `function`, `macroDef` (`#define`), `struct`, `union`, `enum`, `typeAlias` (`typedef`), `field`, `variable`, `import` (`#include`). `.c` and `.h` files use this backend.

`extra.returns` is the function return type, `extra.type` the declared variable / field type, `extra.method` the last callee segment, and `extra.path` / `extra.system` the included header and whether it uses angle brackets.

## C++ specifics

Kinds: `call`, `new`, `function`, `method`, `constructor`, `destructor`, `operator`, `lambda`, `macroDef`, `class`, `struct`, `union`, `enum`, `typeAlias`, `namespace`, `field`, `variable`, `import`.

Templates fill `generics`; `extra.base` lists class bases and `extra.class` names the owning class. Calls and declarations otherwise use the same metadata as C. Extensions are `.cpp`, `.cc`, `.cxx`, `.c++`, `.hpp`, `.hh`, `.hxx` and `.h++`; a plain `.h` is parsed as C unless it is inside a `c++` include tree. Extensionless files in such a tree (for example libc++ `vector` and `string`) use C++ too.
