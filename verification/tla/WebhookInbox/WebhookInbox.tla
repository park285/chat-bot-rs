---- MODULE WebhookInbox ----
EXTENDS Naturals, FiniteSets

CONSTANT Mutation

Messages == {"A", "B"}
ClockSamples == {1, 2}

VARIABLES phase, insertedAt, rowID, status, metadata, acknowledged, wrongResponse, runtime

Init ==
    /\ phase = [m \in Messages |-> "request"]
    /\ insertedAt = [m \in Messages |-> 0]
    /\ rowID = [m \in Messages |-> 0]
    /\ status = [m \in Messages |-> "absent"]
    /\ metadata = {}
    /\ acknowledged = {}
    /\ wrongResponse = FALSE
    /\ runtime = [online |-> TRUE, stranded |-> {}]

HoldingWriter == {m \in Messages : phase[m] \in {"inserted", "withMetadata", "conflict"}}

Running == runtime.online /\ UNCHANGED runtime

AdmitInbox(m) ==
    /\ Running
    /\ phase[m] = "request"
    /\ HoldingWriter = {}
    /\ IF status[m] = "absent"
          THEN /\ phase' = [phase EXCEPT ![m] = "inserted"]
               /\ \E t \in ClockSamples : insertedAt' = [insertedAt EXCEPT ![m] = t]
               /\ rowID' = [rowID EXCEPT ![m] = 1 + Cardinality({n \in Messages : rowID[n] > 0})]
          ELSE /\ phase' = [phase EXCEPT ![m] = "conflict"]
               /\ UNCHANGED <<insertedAt, rowID>>
    /\ UNCHANGED <<status, metadata, acknowledged, wrongResponse>>

InsertMetadata(m) ==
    /\ Running
    /\ phase[m] = "inserted"
    /\ phase' = [phase EXCEPT ![m] = "withMetadata"]
    /\ UNCHANGED <<insertedAt, rowID, status, metadata, acknowledged, wrongResponse>>

Commit(m) ==
    /\ UNCHANGED runtime
    /\ phase[m] = "withMetadata"
    /\ phase' = [phase EXCEPT ![m] = "committed"]
    /\ status' = [status EXCEPT ![m] = "pending"]
    /\ metadata' = IF Mutation = "CommitWithoutMetadata" THEN metadata ELSE metadata \cup {m}
    /\ UNCHANGED <<insertedAt, rowID, acknowledged, wrongResponse>>

CommitResult(m) ==
    /\ Running
    /\ phase[m] = "committed"
    /\ \E outcome \in {"accepted", "failed"} : phase' = [phase EXCEPT ![m] = outcome]
    /\ UNCHANGED <<insertedAt, rowID, status, metadata, acknowledged, wrongResponse>>

Rollback(m) ==
    /\ UNCHANGED runtime
    /\ m \in HoldingWriter
    /\ IF phase[m] = "conflict"
          THEN /\ phase' = [phase EXCEPT ![m] = "duplicate"]
               /\ UNCHANGED <<insertedAt, rowID>>
          ELSE /\ phase' = [phase EXCEPT ![m] = IF Mutation = "RollbackAccepts" THEN "accepted" ELSE "failed"]
               /\ insertedAt' = [insertedAt EXCEPT ![m] = 0]
               /\ rowID' = [rowID EXCEPT ![m] = 0]
    /\ UNCHANGED <<status, metadata, acknowledged, wrongResponse>>

WriteHeader(m) ==
    /\ Running
    /\ phase[m] \in {"accepted", "duplicate", "failed"}
    /\ LET code == IF phase[m] = "failed" \/ (Mutation = "DuplicateUnavailable" /\ phase[m] = "duplicate") THEN 503 ELSE 200
       IN /\ phase' = [phase EXCEPT ![m] = IF code = 200 THEN "ok" ELSE "unavailable"]
          /\ acknowledged' = IF code = 200 THEN acknowledged \cup {m} ELSE acknowledged
          /\ wrongResponse' = (wrongResponse \/ ((phase[m] = "failed") /= (code = 503)))
    /\ UNCHANGED <<insertedAt, rowID, status, metadata>>

Redelivery(m) ==
    /\ Running
    /\ phase[m] \in {"ok", "unavailable"}
    /\ phase' = [phase EXCEPT ![m] = "request"]
    /\ UNCHANGED <<insertedAt, rowID, status, metadata, acknowledged, wrongResponse>>

ProcessLoss ==
    /\ runtime.online
    /\ runtime' = [online |-> FALSE, stranded |-> {m \in Messages : status[m] = "processing"}]
    /\ UNCHANGED <<phase, insertedAt, rowID, status, metadata, acknowledged, wrongResponse>>

StartProcess ==
    /\ ~runtime.online
    /\ HoldingWriter = {}
    /\ runtime' = [runtime EXCEPT !.online = TRUE]
    /\ phase' = [m \in Messages |-> "request"]
    /\ UNCHANGED <<insertedAt, rowID, status, metadata, acknowledged, wrongResponse>>

Older(a, b) ==
    IF Mutation = "OrderByInsertedAt"
       THEN insertedAt[a] < insertedAt[b] \/ (insertedAt[a] = insertedAt[b] /\ rowID[a] < rowID[b])
       ELSE rowID[a] < rowID[b]

ClaimBatch(m) ==
    /\ Running
    /\ HoldingWriter = {}
    /\ status[m] = "pending"
    /\ ~\E n \in Messages : status[n] \in {"pending", "processing"} /\ Older(n, m)
    /\ status' = [status EXCEPT ![m] = "processing"]
    /\ UNCHANGED <<phase, insertedAt, rowID, metadata, acknowledged, wrongResponse>>

MarkSucceeded(m) ==
    /\ Running
    /\ HoldingWriter = {}
    /\ status[m] = "processing"
    /\ m \notin runtime.stranded
    /\ status' = [status EXCEPT ![m] = "completed"]
    /\ UNCHANGED <<phase, insertedAt, rowID, metadata, acknowledged, wrongResponse>>

Next ==
    \/ \E m \in Messages : AdmitInbox(m)
    \/ \E m \in Messages : InsertMetadata(m)
    \/ \E m \in Messages : Commit(m)
    \/ \E m \in Messages : CommitResult(m)
    \/ \E m \in Messages : Rollback(m)
    \/ \E m \in Messages : WriteHeader(m)
    \/ \E m \in Messages : Redelivery(m)
    \/ \E m \in Messages : ClaimBatch(m)
    \/ \E m \in Messages : MarkSucceeded(m)
    \/ ProcessLoss
    \/ StartProcess

AcknowledgedIsDurable == \A m \in acknowledged : status[m] /= "absent"
VisibleRowsHaveMetadata == \A m \in Messages : status[m] /= "absent" => m \in metadata
AdmissionResponseMatchesResult == ~wrongResponse
OneProcessingPerPartition == Cardinality({m \in Messages : status[m] = "processing"}) <= 1
====
