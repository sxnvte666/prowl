; From nvim-treesitter/nvim-treesitter at 37e52c73 (Apache-2.0). Prowl uses @indent.begin, @indent.branch,
; @indent.ignore and @indent.auto; other captures and nvim-only predicates are not applied.

(condition_clause) @indent.begin

((field_initializer_list) @indent.begin
  (#set! indent.start_at_same_line 1))

(access_specifier) @indent.branch
