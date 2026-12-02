-module(example_dep).
-export([decorate/1]).

decorate(Value) ->
    Value.
