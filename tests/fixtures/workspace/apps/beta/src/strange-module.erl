-module('strange-module').
-export(['with space'/1]).

'with space'(Value) ->
    Value.
