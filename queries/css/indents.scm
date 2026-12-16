; From nvim-treesitter/nvim-treesitter at 37e52c73 (Apache-2.0). Prowl uses @indent.begin, @indent.branch,
; @indent.ignore and @indent.auto; other captures and nvim-only predicates are not applied.
[
  (block)
  (declaration)
] @indent.begin

(block
  "}" @indent.branch)

"}" @indent.dedent

(comment) @indent.ignore
