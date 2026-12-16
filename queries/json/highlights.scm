; From tree-sitter/tree-sitter-json at 254c42a64764 (MIT). Prowl: the last matching pattern wins.
(pair
  key: (_) @string.special.key)

(string) @string

(number) @number

[
  (null)
  (true)
  (false)
] @constant.builtin

(escape_sequence) @escape

(comment) @comment
