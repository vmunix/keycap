//! Extra Sublime syntax definitions for common developer languages not bundled
//! in `syntect`'s default set.
use std::sync::LazyLock;
use syntect::parsing::{SyntaxDefinition, SyntaxSet};

const EXTRA: &[&str] = &[
    r#"%YAML 1.2
---
name: TypeScript
file_extensions: [ts, tsx, mts, cts]
scope: source.ts
contexts:
  main:
    - match: '//.*$'
      scope: comment.line.double-slash.ts
    - match: '/\*'
      scope: comment.block.ts
      push: block_comment
    - match: '"'
      scope: string.quoted.double.ts
      push: double_string
    - match: "'"
      scope: string.quoted.single.ts
      push: single_string
    - match: '`'
      scope: string.template.ts
      push: template_string
    - match: '\b(async|await|break|case|catch|class|const|continue|debugger|default|delete|do|else|enum|export|extends|finally|for|from|function|if|implements|import|in|instanceof|interface|keyof|let|namespace|new|of|private|protected|public|readonly|return|satisfies|static|super|switch|this|throw|try|type|typeof|var|void|while|with|yield|as|declare|abstract|override|infer|is)\b'
      scope: keyword.control.ts
    - match: '\b(true|false|null|undefined|NaN|Infinity)\b'
      scope: constant.language.ts
    - match: '\b(any|boolean|never|number|object|string|symbol|unknown|bigint|Promise|Record|Partial|Required|Readonly|Pick|Omit|Array|Map|Set)\b'
      scope: support.type.ts
    - match: '\b0[xX][0-9a-fA-F_]+n?\b|\b0[bB][01_]+n?\b|\b\d[\d_]*(\.[\d_]+)?([eE][+-]?\d+)?n?\b'
      scope: constant.numeric.ts
    - match: '</?[A-Za-z][A-Za-z0-9._-]*'
      scope: entity.name.tag.tsx
  block_comment:
    - meta_scope: comment.block.ts
    - match: '\*/'
      scope: comment.block.ts
      pop: true
  double_string:
    - meta_scope: string.quoted.double.ts
    - match: '\\.'
      scope: constant.character.escape.ts
    - match: '"|\n'
      scope: string.quoted.double.ts
      pop: true
  single_string:
    - meta_scope: string.quoted.single.ts
    - match: '\\.'
      scope: constant.character.escape.ts
    - match: "'|\\n"
      scope: string.quoted.single.ts
      pop: true
  template_string:
    - meta_scope: string.template.ts
    - match: '\\.'
      scope: constant.character.escape.ts
    - match: '`'
      scope: string.template.ts
      pop: true
"#,
    r#"%YAML 1.2
---
name: TOML
file_extensions: [toml]
scope: source.toml
contexts:
  main:
    - match: '#.*$'
      scope: comment.line.number-sign.toml
    - match: '^\s*\[\[?[^\]\n]+\]?\]'
      scope: entity.name.section.toml
    - match: '"'
      scope: string.quoted.double.toml
      push: double_string
    - match: "'"
      scope: string.quoted.single.toml
      push: single_string
    - match: '\b(true|false)\b'
      scope: constant.language.toml
    - match: '\b\d{4}-\d{2}-\d{2}([T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2})?)?\b'
      scope: constant.other.date.toml
    - match: '\b0[xX][0-9a-fA-F_]+\b|\b[+-]?\d[\d_]*(\.[\d_]+)?([eE][+-]?\d+)?\b'
      scope: constant.numeric.toml
    - match: '^[ \t]*[A-Za-z0-9_.-]+(?=\s*=)'
      scope: variable.other.key.toml
  double_string:
    - meta_scope: string.quoted.double.toml
    - match: '\\.'
      scope: constant.character.escape.toml
    - match: '"|\n'
      scope: string.quoted.double.toml
      pop: true
  single_string:
    - meta_scope: string.quoted.single.toml
    - match: "'|\\n"
      scope: string.quoted.single.toml
      pop: true
"#,
    r#"%YAML 1.2
---
name: Dockerfile
file_extensions: [dockerfile, docker]
scope: source.dockerfile
contexts:
  main:
    - match: '#.*$'
      scope: comment.line.number-sign.dockerfile
    - match: '(?i)^\s*(FROM|RUN|CMD|LABEL|MAINTAINER|EXPOSE|ENV|ADD|COPY|ENTRYPOINT|VOLUME|USER|WORKDIR|ARG|ONBUILD|STOPSIGNAL|HEALTHCHECK|SHELL)\b'
      scope: keyword.control.dockerfile
    - match: '(?i)\bAS\b'
      scope: keyword.operator.dockerfile
    - match: '\$\{?[A-Za-z_][A-Za-z0-9_]*\}?'
      scope: variable.other.dockerfile
    - match: '"'
      scope: string.quoted.double.dockerfile
      push: double_string
    - match: "'"
      scope: string.quoted.single.dockerfile
      push: single_string
  double_string:
    - meta_scope: string.quoted.double.dockerfile
    - match: '\\.'
      scope: constant.character.escape.dockerfile
    - match: '"|\n'
      scope: string.quoted.double.dockerfile
      pop: true
  single_string:
    - meta_scope: string.quoted.single.dockerfile
    - match: "'|\\n"
      scope: string.quoted.single.dockerfile
      pop: true
"#,
    r#"%YAML 1.2
---
name: Nix
file_extensions: [nix]
scope: source.nix
contexts:
  main:
    - match: '#.*$'
      scope: comment.line.number-sign.nix
    - match: '/\*'
      scope: comment.block.nix
      push: block_comment
    - match: '"'
      scope: string.quoted.double.nix
      push: double_string
    - match: "''"
      scope: string.quoted.other.nix
      push: indented_string
    - match: '\b(assert|else|if|in|inherit|let|or|rec|then|with|import|builtins)\b'
      scope: keyword.control.nix
    - match: '\b(true|false|null)\b'
      scope: constant.language.nix
    - match: '\b\d+(\.\d+)?\b'
      scope: constant.numeric.nix
  block_comment:
    - meta_scope: comment.block.nix
    - match: '\*/'
      scope: comment.block.nix
      pop: true
  double_string:
    - meta_scope: string.quoted.double.nix
    - match: '\\.'
      scope: constant.character.escape.nix
    - match: '"|\n'
      scope: string.quoted.double.nix
      pop: true
  indented_string:
    - meta_scope: string.quoted.other.nix
    - match: "''"
      scope: string.quoted.other.nix
      pop: true
"#,
    r#"%YAML 1.2
---
name: Swift
file_extensions: [swift]
scope: source.swift
contexts:
  main:
    - match: '//.*$'
      scope: comment.line.double-slash.swift
    - match: '/\*'
      scope: comment.block.swift
      push: block_comment
    - match: '"'
      scope: string.quoted.double.swift
      push: double_string
    - match: '\b(actor|as|associatedtype|async|await|break|case|catch|class|continue|default|defer|deinit|do|else|enum|extension|fallthrough|fileprivate|for|func|guard|if|import|in|init|inout|internal|is|let|mutating|nonmutating|open|operator|override|private|protocol|public|repeat|rethrows|return|self|Self|some|static|struct|subscript|super|switch|throw|throws|try|typealias|var|where|while)\b'
      scope: keyword.control.swift
    - match: '\b(true|false|nil)\b'
      scope: constant.language.swift
    - match: '\b(Any|AnyObject|Array|Bool|Character|Dictionary|Double|Float|Int|Int8|Int16|Int32|Int64|Optional|Result|Set|String|UInt|Void)\b'
      scope: support.type.swift
    - match: '\b0[xX][0-9a-fA-F_]+\b|\b\d[\d_]*(\.[\d_]+)?\b'
      scope: constant.numeric.swift
  block_comment:
    - meta_scope: comment.block.swift
    - match: '\*/'
      scope: comment.block.swift
      pop: true
  double_string:
    - meta_scope: string.quoted.double.swift
    - match: '\\.'
      scope: constant.character.escape.swift
    - match: '"|\n'
      scope: string.quoted.double.swift
      pop: true
"#,
    r#"%YAML 1.2
---
name: Kotlin
file_extensions: [kt, kts, kotlin]
scope: source.kotlin
contexts:
  main:
    - match: '//.*$'
      scope: comment.line.double-slash.kotlin
    - match: '/\*'
      scope: comment.block.kotlin
      push: block_comment
    - match: '"'
      scope: string.quoted.double.kotlin
      push: double_string
    - match: "'"
      scope: string.quoted.single.kotlin
      push: single_string
    - match: '\b(abstract|actual|annotation|as|break|by|catch|class|companion|const|constructor|continue|crossinline|data|do|else|enum|expect|external|final|finally|for|fun|get|if|import|in|infix|init|inline|inner|interface|internal|is|lateinit|noinline|object|open|operator|out|override|package|private|protected|public|reified|return|sealed|set|super|suspend|tailrec|this|throw|try|typealias|val|var|vararg|when|where|while)\b'
      scope: keyword.control.kotlin
    - match: '\b(true|false|null)\b'
      scope: constant.language.kotlin
    - match: '\b(Any|Boolean|Byte|Char|Double|Float|Int|List|Long|Map|Nothing|Pair|Set|Short|String|Unit)\b'
      scope: support.type.kotlin
    - match: '\b0[xX][0-9a-fA-F_]+[uUlL]*\b|\b\d[\d_]*(\.[\d_]+)?[fFdDlLuU]?\b'
      scope: constant.numeric.kotlin
  block_comment:
    - meta_scope: comment.block.kotlin
    - match: '\*/'
      scope: comment.block.kotlin
      pop: true
  double_string:
    - meta_scope: string.quoted.double.kotlin
    - match: '\\.'
      scope: constant.character.escape.kotlin
    - match: '"|\n'
      scope: string.quoted.double.kotlin
      pop: true
  single_string:
    - meta_scope: string.quoted.single.kotlin
    - match: '\\.'
      scope: constant.character.escape.kotlin
    - match: "'|\\n"
      scope: string.quoted.single.kotlin
      pop: true
"#,
    r#"%YAML 1.2
---
name: Zig
file_extensions: [zig]
scope: source.zig
contexts:
  main:
    - match: '//.*$'
      scope: comment.line.double-slash.zig
    - match: '"'
      scope: string.quoted.double.zig
      push: double_string
    - match: "'"
      scope: string.quoted.single.zig
      push: single_string
    - match: '@[A-Za-z_][A-Za-z0-9_]*'
      scope: support.function.builtin.zig
    - match: '\b(addrspace|align|allowzero|and|anyframe|anytype|asm|async|await|break|callconv|catch|comptime|const|continue|defer|else|enum|errdefer|error|export|extern|fn|for|if|inline|linksection|noalias|noinline|nosuspend|opaque|or|orelse|packed|pub|resume|return|struct|suspend|switch|test|threadlocal|try|union|unreachable|var|volatile|while)\b'
      scope: keyword.control.zig
    - match: '\b(true|false|null|undefined)\b'
      scope: constant.language.zig
    - match: '\b(anyerror|bool|comptime_float|comptime_int|f16|f32|f64|f80|f128|[iu]\d+|isize|noreturn|type|usize|void)\b'
      scope: support.type.zig
    - match: '\b0[xX][0-9a-fA-F_]+\b|\b0[bB][01_]+\b|\b\d[\d_]*(\.[\d_]+)?\b'
      scope: constant.numeric.zig
  double_string:
    - meta_scope: string.quoted.double.zig
    - match: '\\.'
      scope: constant.character.escape.zig
    - match: '"|\n'
      scope: string.quoted.double.zig
      pop: true
  single_string:
    - meta_scope: string.quoted.single.zig
    - match: '\\.'
      scope: constant.character.escape.zig
    - match: "'|\\n"
      scope: string.quoted.single.zig
      pop: true
"#,
];

pub(super) fn syntax_set() -> &'static SyntaxSet {
    static SET: LazyLock<SyntaxSet> = LazyLock::new(|| {
        let mut builder = SyntaxSet::load_defaults_newlines().into_builder();
        for definition in EXTRA {
            let syntax = SyntaxDefinition::load_from_str(definition, true, None)
                .expect("valid bundled sublime syntax");
            builder.add(syntax);
        }
        builder.build()
    });
    &SET
}
