---- MODULE ReplyOwnership ----
EXTENDS Naturals, Sequences

CONSTANT Mutation

Leases == {"owned", "expired", "replaced"}
Phases == {"start", "guard", "allowed", "flight", "receipt", "done"}
Kinds == {"marker", "outbox"}

VARIABLES lease, phase, kind, grants, applied, canceled, finalized
vars == <<lease, phase, kind, grants, applied, canceled, finalized>>

Init ==
    /\ lease = "owned"
    /\ phase = "start"
    /\ kind \in Kinds
    /\ grants = <<>>
    /\ applied = "none"
    /\ canceled = FALSE
    /\ finalized = FALSE

Expire ==
    /\ lease = "owned"
    /\ lease' = "expired"
    /\ UNCHANGED <<phase, kind, grants, applied, canceled, finalized>>

Replace ==
    /\ lease = "expired"
    /\ lease' = "replaced"
    /\ UNCHANGED <<phase, kind, grants, applied, canceled, finalized>>

Stage ==
    /\ phase = "start"
    /\ phase' = IF lease = "owned" THEN "guard" ELSE "done"
    /\ UNCHANGED <<lease, kind, grants, applied, canceled, finalized>>

Authorize ==
    LET permit == \/ lease = "owned"
                  \/ (Mutation = "TrustMarker" /\ kind = "marker" /\ Len(grants) = 0)
                  \/ (Mutation = "TrustReissue" /\ Len(grants) = 1)
                  \/ (Mutation = "IgnoreToken" /\ lease = "replaced")
    IN
    /\ phase = "guard"
    /\ phase' = IF permit THEN "allowed" ELSE "done"
    /\ grants' = IF permit THEN Append(grants, lease) ELSE grants
    /\ UNCHANGED <<lease, kind, applied, canceled, finalized>>

Dispatch ==
    /\ phase = "allowed"
    /\ phase' = "flight"
    /\ UNCHANGED <<lease, kind, grants, applied, canceled, finalized>>

Response ==
    /\ phase = "flight"
    /\ phase' \in IF Len(grants) = 1 THEN {"guard", "receipt", "done"} ELSE {"receipt", "done"}
    /\ UNCHANGED <<lease, kind, grants, applied, canceled, finalized>>

Cancel ==
    /\ phase # "done" /\ ~canceled
    /\ canceled' = TRUE
    /\ phase' = IF phase = "receipt" /\ kind = "outbox" THEN "receipt" ELSE "done"
    /\ UNCHANGED <<lease, kind, grants, applied, finalized>>

CommitReceipt ==
    LET accepted == \/ lease = "owned"
                    \/ (Mutation = "WriteExpired" /\ lease = "expired")
                    \/ (Mutation = "WriteReplaced" /\ lease = "replaced")
    IN
    /\ phase = "receipt"
    /\ phase' = "done"
    /\ applied' \in IF accepted THEN {"none", lease} ELSE {"none"}
    /\ UNCHANGED <<lease, kind, grants, canceled, finalized>>

Finalize ==
    /\ ~finalized
    /\ phase = "done" \/ (Mutation = "SkipWait" /\ canceled)
    /\ finalized' = TRUE
    /\ UNCHANGED <<lease, phase, kind, grants, applied, canceled>>

Next ==
    \/ Expire \/ Replace \/ Stage \/ Authorize \/ Dispatch
    \/ Response \/ Cancel \/ CommitReceipt \/ Finalize

TypeOK ==
    /\ lease \in Leases /\ phase \in Phases /\ kind \in Kinds
    /\ Len(grants) \in 0..2
    /\ \A i \in 1..Len(grants) : grants[i] \in Leases
    /\ applied \in Leases \cup {"none"}
    /\ canceled \in BOOLEAN /\ finalized \in BOOLEAN

EachGrantOwned == \A i \in 1..Len(grants) : grants[i] = "owned"
ReceiptOwned == applied \in {"none", "owned"}
ReceiptDrained == finalized => phase # "receipt"

====
