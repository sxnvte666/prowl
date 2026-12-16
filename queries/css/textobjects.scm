; From nvim-treesitter/nvim-treesitter-textobjects at 5c7b026 (Apache-2.0). Several captures with one
; name in a match form one object; #offset! is not applied (it only shapes objects Prowl does not bind).
[
  (integer_value)
  (float_value)
  (color_value)
] @number.inner

(declaration
  (property_name) @assignment.lhs
  .
  ":"
  _+ @assignment.inner @assignment.rhs
  ";") @assignment.outer

(declaration
  (property_name) @assignment.inner)

(comment) @comment.outer
