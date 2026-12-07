---- MODULE DrawQuota ----
EXTENDS Integers, FiniteSets

CONSTANT Mutation

Msgs == {"m1", "m2"}
Tries == {1, 2}
Days == {0, 1}
Limits == {1, 2}
NoRow == -1
NoToken == <<"none", 0>>
Attempts == Msgs \X Tries

RowStates == {"absent", "reserved", "provider_started", "handoff_completed", "failed", "outcome_unknown", "released"}
Counted == {"reserved", "provider_started", "handoff_completed", "failed", "outcome_unknown"}
Active == {"reserved", "provider_started", "outcome_unknown"}
Leased == {"reserved", "provider_started"}
Phases == {"idle", "reserved", "started", "generated", "sending", "settle", "done"}
Results == {"", "released", "failed", "handoff_completed", "outcome_unknown"}

VARIABLES limit, day, usage, rowSt, rowTok, rowDate, rowLive, pc, result, attempted, calls, delivered, pruned

vars == <<limit, day, usage, rowSt, rowTok, rowDate, rowLive, pc, result, attempted, calls, delivered, pruned>>
rowVars == <<rowSt, rowTok, rowDate, rowLive>>
ghostVars == <<calls, delivered, pruned>>

Init ==
    /\ limit \in Limits
    /\ day = 0
    /\ usage = [d \in Days |-> NoRow]
    /\ rowSt = [m \in Msgs |-> "absent"]
    /\ rowTok = [m \in Msgs |-> NoToken]
    /\ rowDate = [m \in Msgs |-> 0]
    /\ rowLive = [m \in Msgs |-> FALSE]
    /\ pc = [a \in Attempts |-> "idle"]
    /\ result = [a \in Attempts |-> ""]
    /\ attempted = [a \in Attempts |-> FALSE]
    /\ calls = [m \in Msgs |-> 0]
    /\ delivered = [m \in Msgs |-> FALSE]
    /\ pruned = [d \in Days |-> FALSE]

Refund(u, d) ==
    IF u[d] = NoRow THEN u ELSE [u EXCEPT ![d] = IF @ - 1 > 0 THEN @ - 1 ELSE 0]

CanCharge(u, d) ==
    IF u[d] = NoRow THEN limit >= 1 ELSE u[d] < limit

Charge(u, d) ==
    IF u[d] = NoRow THEN [u EXCEPT ![d] = 1] ELSE [u EXCEPT ![d] = @ + 1]

TakeRow(m, a) ==
    /\ rowSt' = [rowSt EXCEPT ![m] = "reserved"]
    /\ rowTok' = [rowTok EXCEPT ![m] = a]
    /\ rowDate' = [rowDate EXCEPT ![m] = day]
    /\ rowLive' = [rowLive EXCEPT ![m] = TRUE]

ExpiredState(m) ==
    IF rowSt[m] \in Leased /\ ~rowLive[m]
        THEN IF rowSt[m] = "reserved" THEN "released" ELSE "outcome_unknown"
        ELSE rowSt[m]

ExpiryRefund(m) ==
    IF rowSt[m] = "reserved" /\ ~rowLive[m] THEN Refund(usage, rowDate[m]) ELSE usage

Reserve(a) ==
    LET m == a[1] IN
    /\ pc[a] = "idle"
    /\ IF rowSt[m] = "absent"
          THEN IF CanCharge(usage, day)
                  THEN /\ TakeRow(m, a)
                       /\ usage' = Charge(usage, day)
                       /\ pc' = [pc EXCEPT ![a] = "reserved"]
                  ELSE /\ pc' = [pc EXCEPT ![a] = "done"]
                       /\ UNCHANGED <<usage, rowVars>>
          ELSE LET st == ExpiredState(m)
                   u == ExpiryRefund(m)
               IN IF st # "released"
                     THEN /\ rowSt' = [rowSt EXCEPT ![m] = st]
                          /\ usage' = u
                          /\ pc' = [pc EXCEPT ![a] = "done"]
                          /\ UNCHANGED <<rowTok, rowDate, rowLive>>
                     ELSE IF CanCharge(u, day)
                             THEN /\ TakeRow(m, a)
                                  /\ usage' = Charge(u, day)
                                  /\ pc' = [pc EXCEPT ![a] = "reserved"]
                             ELSE /\ pc' = [pc EXCEPT ![a] = "done"]
                                  /\ UNCHANGED <<usage, rowVars>>
    /\ UNCHANGED <<limit, day, result, attempted, ghostVars>>

SkipStart(a) ==
    /\ pc[a] = "reserved"
    /\ pc' = [pc EXCEPT ![a] = "settle"]
    /\ UNCHANGED <<limit, day, usage, rowVars, result, attempted, ghostVars>>

Start(a) ==
    LET m == a[1] IN
    /\ pc[a] = "reserved"
    /\ IF rowTok[m] = a /\ rowSt[m] = "reserved" /\ rowLive[m]
          THEN /\ rowSt' = [rowSt EXCEPT ![m] = "provider_started"]
               /\ attempted' = [attempted EXCEPT ![a] = TRUE]
               /\ pc' = [pc EXCEPT ![a] = "started"]
               /\ UNCHANGED result
          ELSE /\ result' = [result EXCEPT ![a] = "outcome_unknown"]
               /\ pc' = [pc EXCEPT ![a] = "settle"]
               /\ UNCHANGED <<rowSt, attempted>>
    /\ UNCHANGED <<limit, day, usage, rowTok, rowDate, rowLive, ghostVars>>

Generate(a) ==
    LET m == a[1] IN
    /\ pc[a] = "started"
    /\ \E r \in {"unsent", "failed", "outcome_unknown", "image"} :
          /\ calls' = IF r = "unsent" THEN calls ELSE [calls EXCEPT ![m] = @ + 1]
          /\ IF r = "image"
                THEN /\ pc' = [pc EXCEPT ![a] = "generated"]
                     /\ UNCHANGED result
                ELSE /\ result' = [result EXCEPT ![a] = IF r = "unsent" THEN "released" ELSE r]
                     /\ pc' = [pc EXCEPT ![a] = "settle"]
    /\ UNCHANGED <<limit, day, usage, rowVars, attempted, delivered, pruned>>

CheckClaim(a) ==
    LET m == a[1] IN
    /\ pc[a] = "generated"
    /\ IF rowTok[m] = a /\ rowSt[m] = "provider_started" /\ rowLive[m]
          THEN /\ pc' = [pc EXCEPT ![a] = "sending"]
               /\ UNCHANGED result
          ELSE /\ result' = [result EXCEPT ![a] = "outcome_unknown"]
               /\ pc' = [pc EXCEPT ![a] = "settle"]
    /\ UNCHANGED <<limit, day, usage, rowVars, attempted, ghostVars>>

SendImage(a) ==
    LET m == a[1] IN
    /\ pc[a] = "sending"
    /\ \E sent \in BOOLEAN :
          /\ delivered' = [delivered EXCEPT ![m] = TRUE]
          /\ result' = [result EXCEPT ![a] = IF sent THEN "handoff_completed" ELSE "outcome_unknown"]
    /\ pc' = [pc EXCEPT ![a] = "settle"]
    /\ UNCHANGED <<limit, day, usage, rowVars, attempted, calls, pruned>>

Final(a) ==
    IF result[a] # "" THEN result[a]
    ELSE IF attempted[a] THEN "outcome_unknown" ELSE "released"

Applies(m, a, res) ==
    /\ rowTok[m] = a
    /\ \/ rowSt[m] = "reserved" /\ res = "released"
       \/ Mutation = "AllowReleasedToReleased" /\ rowSt[m] = "released" /\ res = "released"
       \/ rowSt[m] = "reserved" /\ res = "outcome_unknown"
       \/ rowSt[m] = "provider_started" /\ res = "outcome_unknown"
       \/ rowSt[m] = "provider_started" /\ res \in {"handoff_completed", "failed", "released"} /\ rowLive[m]

Finish(a) ==
    LET m == a[1]
        res == Final(a)
    IN
    /\ pc[a] = "settle"
    /\ IF Applies(m, a, res)
          THEN /\ rowSt' = [rowSt EXCEPT ![m] = res]
               /\ usage' = IF res = "released" THEN Refund(usage, rowDate[m]) ELSE usage
          ELSE UNCHANGED <<rowSt, usage>>
    /\ pc' = [pc EXCEPT ![a] = "done"]
    /\ UNCHANGED <<limit, day, rowTok, rowDate, rowLive, result, attempted, ghostVars>>

LeaseExpires(m) ==
    /\ rowSt[m] \in Leased
    /\ rowLive[m]
    /\ rowLive' = [rowLive EXCEPT ![m] = FALSE]
    /\ UNCHANGED <<limit, day, usage, rowSt, rowTok, rowDate, pc, result, attempted, ghostVars>>

Sweep(m) ==
    /\ rowSt[m] \in Leased
    /\ ~rowLive[m]
    /\ rowSt' = [rowSt EXCEPT ![m] = ExpiredState(m)]
    /\ usage' = ExpiryRefund(m)
    /\ UNCHANGED <<limit, day, rowTok, rowDate, rowLive, pc, result, attempted, ghostVars>>

NextDay ==
    /\ day + 1 \in Days
    /\ day' = day + 1
    /\ UNCHANGED <<limit, usage, rowVars, pc, result, attempted, ghostVars>>

PruneUsage(d) ==
    /\ d < day
    /\ usage[d] # NoRow
    /\ \A m \in Msgs : ~(rowDate[m] = d /\ rowSt[m] \in Active)
    /\ usage' = [usage EXCEPT ![d] = NoRow]
    /\ pruned' = [pruned EXCEPT ![d] = TRUE]
    /\ UNCHANGED <<limit, day, rowVars, pc, result, attempted, calls, delivered>>

Next ==
    \/ \E a \in Attempts : Reserve(a) \/ SkipStart(a) \/ Start(a) \/ Generate(a) \/ CheckClaim(a) \/ SendImage(a) \/ Finish(a)
    \/ \E m \in Msgs : LeaseExpires(m) \/ Sweep(m)
    \/ NextDay
    \/ \E d \in Days : PruneUsage(d)

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ limit \in Limits
    /\ day \in Days
    /\ usage \in [Days -> {NoRow} \cup 0..2]
    /\ rowSt \in [Msgs -> RowStates]
    /\ rowTok \in [Msgs -> Attempts \cup {NoToken}]
    /\ rowDate \in [Msgs -> Days]
    /\ rowLive \in [Msgs -> BOOLEAN]
    /\ pc \in [Attempts -> Phases]
    /\ result \in [Attempts -> Results]
    /\ attempted \in [Attempts -> BOOLEAN]
    /\ calls \in [Msgs -> 0..2]
    /\ delivered \in [Msgs -> BOOLEAN]
    /\ pruned \in [Days -> BOOLEAN]

ChargedOn(d) == Cardinality({m \in Msgs : rowSt[m] \in Counted /\ rowDate[m] = d})

UsageMatchesLedger ==
    \A d \in Days :
        /\ usage[d] # NoRow => usage[d] = ChargedOn(d)
        /\ usage[d] = NoRow /\ ~pruned[d] => ChargedOn(d) = 0

WithinLimit == \A d \in Days : ChargedOn(d) <= limit

SingleProviderCall == \A m \in Msgs : calls[m] <= 1

DeliveredStaysCharged ==
    \A m \in Msgs : delivered[m] => rowSt[m] \in {"provider_started", "handoff_completed", "outcome_unknown"}
====
