---- MODULE EmoticonReceipt ----
EXTENDS Naturals
CONSTANTS Mutation, Handlers, Restarts
Workers == 1..Handlers
Images == {1, 2}
Final == {"delivered", "unknown", "failed"}
Initial == [stage |-> "start", image |-> 0, request |-> 0]
Empty == [state |-> "absent", request |-> 0, bytes |-> 0]
Prepared(img) == [state |-> "prepared", request |-> img, bytes |-> img]

VARIABLES row, workers, restarts, original, terminal, badDispatch, fromFinal
vars == <<row, workers, restarts, original, terminal, badDispatch, fromFinal>>

Init ==
    /\ row = Empty /\ original = 0 /\ terminal = "absent"
    /\ workers = [i \in Workers |-> Initial]
    /\ restarts = 0 /\ badDispatch = FALSE /\ fromFinal = FALSE

Receive(i, stored, image) ==
    LET ready == stored.state = "prepared" \/ Mutation = "ReplayFinal"
    IN /\ workers' = [workers EXCEPT ![i] = [stage |-> IF ready THEN "ready" ELSE "done",
                                             image |-> IF ready THEN image ELSE 0,
                                             request |-> IF ready THEN stored.request ELSE 0]]
       /\ fromFinal' = (stored.state \in Final /\ workers'[i].stage = "ready")

Read(i) ==
    /\ workers[i].stage = "start"
    /\ IF row.state = "absent" THEN
          /\ workers' = [workers EXCEPT ![i].stage = "select"]
          /\ UNCHANGED fromFinal
       ELSE Receive(i, row, row.bytes)
    /\ UNCHANGED <<row, restarts, original, terminal, badDispatch>>

Prepare(i, img) ==
    LET insert == row.state = "absent" \/ (row.state = "prepared" /\ Mutation = "ReplaceWinner")
        stored == IF insert THEN Prepared(img) ELSE row
        chosen == IF Mutation = "UseLocalChoice" THEN img ELSE stored.bytes
    IN /\ workers[i].stage = "select"
       /\ row' = stored
       /\ original' = IF original = 0 THEN img ELSE original
       /\ Receive(i, stored, chosen)
       /\ UNCHANGED <<restarts, terminal, badDispatch>>

PrepareFailure(i, img) ==
    /\ workers[i].stage = "select"
    /\ workers' = [workers EXCEPT ![i] = [stage |-> IF Mutation = "IgnoreWriteError" THEN "ready" ELSE "done",
                                          image |-> img, request |-> img]]
    /\ UNCHANGED <<row, restarts, original, terminal, badDispatch, fromFinal>>

Dispatch(i) ==
    /\ workers[i].stage = "ready"
    /\ workers' = [workers EXCEPT ![i].stage = "sent",
                                 ![i].request = IF Mutation = "NewRequestOnReplay" /\ restarts > 0 THEN 3 ELSE @]
    /\ badDispatch' = (original = 0 \/ workers[i].image # original \/ workers'[i].request # original)
    /\ UNCHANGED <<row, restarts, original, terminal, fromFinal>>

Settle(i, result) ==
    LET update == row.state = "prepared" \/ Mutation = "OverwriteFinal"
        keep == IF result = "prepared" THEN Mutation # "ClearRetry" ELSE Mutation = "KeepBytes"
        changed == [row EXCEPT !.state = result, !.bytes = IF keep THEN @ ELSE 0]
    IN /\ workers[i].stage = "sent"
       /\ row' = IF update THEN changed ELSE row
       /\ terminal' = IF terminal = "absent" /\ result \in Final THEN result ELSE terminal
       /\ workers' = [workers EXCEPT ![i].stage = "done"]
       /\ UNCHANGED <<restarts, original, badDispatch, fromFinal>>

Abandon(i) ==
    /\ workers[i].stage \in {"ready", "sent"}
    /\ workers' = [workers EXCEPT ![i].stage = "done"]
    /\ UNCHANGED <<row, restarts, original, terminal, badDispatch, fromFinal>>

Restart ==
    /\ restarts < Restarts
    /\ restarts' = restarts + 1
    /\ workers' = [i \in Workers |-> Initial]
    /\ row' = IF Mutation = "LoseOnRestart" THEN Empty ELSE row
    /\ UNCHANGED <<original, terminal, badDispatch, fromFinal>>

Next ==
    \/ Restart
    \/ \E i \in Workers : Read(i) \/ Dispatch(i) \/ Abandon(i)
                          \/ (\E img \in Images : Prepare(i, img) \/ PrepareFailure(i, img))
                          \/ (\E result \in Final \cup {"prepared"} : Settle(i, result))
    \/ /\ \A i \in Workers : workers[i].stage = "done"
       /\ UNCHANGED vars

FirstSelectionPinned == original = 0 \/ row.request = original
DispatchUsesSelection == ~badDispatch
TerminalReadStops == ~fromFinal
TerminalStable == terminal \in Final => row.state = terminal
RetryHasBytes == row.state = "prepared" => row.bytes = original /\ original # 0
TerminalReleasesBytes == row.state \in Final => row.bytes = 0
====
