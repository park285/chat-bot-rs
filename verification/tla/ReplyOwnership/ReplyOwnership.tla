---- MODULE ReplyOwnership ----
EXTENDS Naturals, Sequences

CONSTANTS Mutation, SendLimit, QueryLimit, ReissueLimit

Leases == {"owned", "expired", "replaced"}
Phases == {"start", "guard", "allowed", "flight", "status", "wait", "receipt", "done"}
Kinds == {"marker", "outbox"}
Causes == {"confirmed", "denied", "unsent", "limited", "failed", "permanent",
           "ambiguous", "status", "window"}
Outcomes == {"success", "unsent", "permanent", "unknown"}

VARIABLES lease, phase, kind, grants, applied, canceled, finalized,
          sends, queries, generation, admitted, limited, remembered, elapsed,
          cause, outcome
settlement == <<applied, canceled, finalized>>
counters == <<sends, queries, generation>>
history == <<admitted, limited, remembered, elapsed>>
result == <<cause, outcome>>
delivery == <<counters, history, result>>
vars == <<lease, phase, kind, grants, settlement, delivery>>

Init ==
    /\ lease = "owned"
    /\ phase = "start"
    /\ kind \in Kinds
    /\ grants = <<>>
    /\ applied = "none"
    /\ canceled = FALSE
    /\ finalized = FALSE
    /\ sends = 0
    /\ queries = 0
    /\ generation = 0
    /\ admitted = FALSE
    /\ limited = FALSE
    /\ remembered = FALSE
    /\ elapsed = FALSE
    /\ cause = "none"
    /\ outcome = "none"

Class(last) ==
    CASE last = "confirmed" -> "success"
      [] last \in {"denied", "unsent", "failed"} -> "unsent"
      [] last = "status" /\ Mutation = "StatusAsUnsent" -> "unsent"
      [] last = "permanent" -> "permanent"
      [] last \in {"limited", "ambiguous", "window"} -> "unknown"
      [] last = "status" /\ Mutation # "StatusAsUnsent" -> "unknown"

Replaceable == IF Mutation = "DowngradePermanent" THEN {"unsent", "permanent"} ELSE {"unsent"}

Settle(last) ==
    /\ cause' = last
    /\ outcome' = IF remembered /\ Class(last) \in Replaceable THEN "unknown" ELSE Class(last)
    /\ phase' \in {"receipt", "done"}

Expire ==
    /\ lease = "owned"
    /\ lease' = "expired"
    /\ UNCHANGED <<phase, kind, grants, settlement, delivery>>

Replace ==
    /\ lease = "expired"
    /\ lease' = "replaced"
    /\ UNCHANGED <<phase, kind, grants, settlement, delivery>>

Stage ==
    /\ phase = "start"
    /\ phase' = IF lease = "owned" THEN "guard" ELSE "done"
    /\ UNCHANGED <<lease, kind, grants, settlement, delivery>>

Authorize ==
    LET permit == \/ lease = "owned"
                  \/ (Mutation = "TrustMarker" /\ kind = "marker" /\ Len(grants) = 0)
                  \/ (Mutation = "TrustReissue" /\ generation > 0)
                  \/ (Mutation = "TrustResend" /\ sends = SendLimit - 1)
                  \/ (Mutation = "IgnoreToken" /\ lease = "replaced")
    IN
    /\ phase = "guard"
    /\ IF permit
       THEN phase' = "allowed" /\ grants' = Append(grants, lease) /\ UNCHANGED result
       ELSE Settle("denied") /\ UNCHANGED grants
    /\ UNCHANGED <<lease, kind, settlement, counters, history>>

Dispatch ==
    /\ phase = "allowed"
    /\ phase' = "flight"
    /\ UNCHANGED <<lease, kind, grants, settlement, delivery>>

Reissue ==
    /\ phase = "flight" /\ generation < ReissueLimit
    /\ phase' = "guard"
    /\ generation' = generation + 1
    /\ UNCHANGED <<lease, kind, grants, settlement, sends, queries, history, result>>

RefuseAdmission ==
    LET retry == sends + 1 < SendLimit \/ (Mutation = "OverrunSends" /\ sends < SendLimit)
    IN
    /\ phase = "flight"
    /\ \E last \in {"unsent", "limited"} :
        /\ limited' = (limited \/ last = "limited")
        /\ IF retry
           THEN /\ phase' = "wait"
                /\ remembered' = (remembered \/ (last = "limited" /\ Mutation # "ForgetLimit"))
                /\ UNCHANGED result
           ELSE Settle(last) /\ UNCHANGED remembered
    /\ UNCHANGED <<lease, kind, grants, settlement, counters, admitted, elapsed>>

EndAdmission ==
    /\ phase = "flight"
    /\ \E last \in {"permanent", "ambiguous"} : Settle(last)
    /\ UNCHANGED <<lease, kind, grants, settlement, counters, history>>

Admit ==
    /\ phase = "flight"
    /\ admitted' = TRUE
    /\ \/ phase' = "status" /\ UNCHANGED result
       \/ \E last \in {"confirmed", "failed", "ambiguous"} : Settle(last)
    /\ UNCHANGED <<lease, kind, grants, settlement, counters, limited, remembered, elapsed>>

SettleStatus ==
    /\ phase = "status"
    /\ \E last \in {"confirmed", "failed", "permanent", "ambiguous"} : Settle(last)
    /\ UNCHANGED <<lease, kind, grants, settlement, counters, history>>

FailStatus ==
    LET used == IF Mutation = "SharedCounter" THEN sends + queries ELSE queries
        retry == used + 1 < QueryLimit \/ (Mutation = "OverrunQueries" /\ used < QueryLimit)
    IN
    /\ phase = "status"
    /\ IF ~retry THEN Settle("status")
       ELSE IF elapsed /\ Mutation # "IgnoreWindow" THEN Settle("window")
       ELSE phase' = "wait" /\ UNCHANGED result
    /\ UNCHANGED <<lease, kind, grants, settlement, counters, history>>

Elapse ==
    /\ phase = "status" /\ ~elapsed
    /\ elapsed' = TRUE
    /\ UNCHANGED <<lease, phase, kind, grants, settlement, counters, admitted, limited, remembered, result>>

TimeOut ==
    /\ phase = "status" /\ elapsed
    /\ Settle("window")
    /\ UNCHANGED <<lease, kind, grants, settlement, counters, history>>

Resume ==
    LET resend == ~admitted \/ Mutation = "ResendAdmitted"
    IN
    /\ phase = "wait"
    /\ phase' = IF resend THEN "guard" ELSE "status"
    /\ sends' = IF admitted THEN sends ELSE sends + 1
    /\ queries' = IF admitted THEN queries + 1 ELSE queries
    /\ generation' = IF resend THEN 0 ELSE generation
    /\ UNCHANGED <<lease, kind, grants, settlement, history, result>>

Cancel ==
    /\ phase # "done" /\ ~canceled
    /\ canceled' = TRUE
    /\ phase' = IF phase = "receipt" /\ kind = "outbox" /\ cause # "denied" /\ outcome # "unsent"
                THEN "receipt" ELSE "done"
    /\ UNCHANGED <<lease, kind, grants, applied, finalized, delivery>>

CommitReceipt ==
    LET accepted == \/ lease = "owned"
                    \/ (Mutation = "WriteExpired" /\ lease = "expired")
                    \/ (Mutation = "WriteReplaced" /\ lease = "replaced")
    IN
    /\ phase = "receipt"
    /\ phase' = "done"
    /\ applied' \in IF accepted THEN {"none", lease} ELSE {"none"}
    /\ UNCHANGED <<lease, kind, grants, canceled, finalized, delivery>>

Finalize ==
    /\ ~finalized
    /\ phase = "done" \/ (Mutation = "SkipWait" /\ canceled /\ cause = "confirmed")
    /\ finalized' = TRUE
    /\ UNCHANGED <<lease, phase, kind, grants, applied, canceled, delivery>>

Next ==
    \/ Expire \/ Replace \/ Stage \/ Authorize \/ Dispatch
    \/ Reissue \/ RefuseAdmission \/ EndAdmission \/ Admit
    \/ SettleStatus \/ FailStatus \/ Elapse \/ TimeOut \/ Resume
    \/ Cancel \/ CommitReceipt \/ Finalize

TypeOK ==
    /\ lease \in Leases /\ phase \in Phases /\ kind \in Kinds
    /\ \A i \in 1..Len(grants) : grants[i] \in Leases
    /\ applied \in Leases \cup {"none"}
    /\ canceled \in BOOLEAN /\ finalized \in BOOLEAN
    /\ sends \in Nat /\ queries \in Nat /\ generation \in 0..ReissueLimit
    /\ admitted \in BOOLEAN /\ limited \in BOOLEAN
    /\ remembered \in BOOLEAN /\ elapsed \in BOOLEAN
    /\ cause \in Causes \cup {"none"} /\ outcome \in Outcomes \cup {"none"}

EachGrantOwned == \A i \in 1..Len(grants) : grants[i] = "owned"
ReceiptOwned == applied \in {"none", "owned"}
ReceiptDrained == finalized => phase # "receipt"
SendsBounded ==
    /\ sends < SendLimit
    /\ Len(grants) <= (sends + 1) * (ReissueLimit + 1)
QueriesBounded == queries < QueryLimit
StatusBudgetKept == cause = "status" => queries + 1 >= QueryLimit
AdmittedStopsHandoff == admitted => phase \notin {"guard", "allowed", "flight"}
WindowStopsRetry == elapsed => phase # "wait"
LimitedNotUnsent == limited => outcome # "unsent"
AdmittedUnsentOnlyFailed == admitted /\ outcome = "unsent" => cause = "failed"
PermanentKept == cause = "permanent" => outcome = "permanent"

====
