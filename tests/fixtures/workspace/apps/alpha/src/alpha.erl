%% @doc Semantic indexing fixture.
-module(alpha).
-behaviour(alpha_behaviour).
-include("shared.hrl").
-export([run/1, run/2, handle/1, shadow/1, clauses/1, unicode/1]).
-export_type([state/0]).

-record(local, {value = 0}).
-type state() :: #local{} | #shared{}.

-spec run(integer()) -> state().
run(Value) ->
    #local{value = example_dep:decorate(beta:twice(?ADD(Value)))}.

run(Left, Right) ->
    #shared{value = beta:twice(Left + Right + ?VALUE + ?VALUE())}.

handle(Value) ->
    lists:reverse([Value]).

shadow(Value) ->
    Function = fun(Value) -> Value + 1 end,
    {Value, Function(Value)}.

clauses(0) -> 0;
clauses(Number) -> clauses(Number - 1).

unicode(Value) ->
    Text = <<"café"/utf8>>, {Text, 'strange-module':'with space'(Value)}.
