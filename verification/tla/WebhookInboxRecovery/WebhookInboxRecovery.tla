---- MODULE WebhookInboxRecovery ----
EXTENDS Naturals, FiniteSets

CONSTANT Mutation

Msgs == {"A", "B"}
Order == [m \in Msgs |-> IF m = "A" THEN 1 ELSE 2]
Tokens == 1..4
MaxAttempts == 2
Terminal == {"completed", "manual_review"}
Statuses == {"pending", "processing", "completed", "manual_review"}
EvidenceValues == {"none", "live", "started", "waiting", "done", "permanent"}
Outcomes == {"", "success", "failed", "permanent", "unknown", "unattempted", "stale"}
Phases == {"free", "run", "settle", "done"}
NoExec == [msg |-> "none", phase |-> "free", outcome |-> "", att |-> 0]

VARIABLES st, tok, att, live, ev, nextTok, exec, held, wrongRecovery, expiredWrite

vars == <<st, tok, att, live, ev, nextTok, exec, held, wrongRecovery, expiredWrite>>
rowVars == <<st, tok, att, live>>

Init ==
    /\ st = [m \in Msgs |-> "pending"]
    /\ tok = [m \in Msgs |-> 0]
    /\ att = [m \in Msgs |-> 0]
    /\ live = [m \in Msgs |-> FALSE]
    /\ ev = [m \in Msgs |-> "none"]
    /\ nextTok = 1
    /\ exec = [t \in Tokens |-> NoExec]
    /\ wrongRecovery = FALSE
    /\ expiredWrite = FALSE
    /\ held = [t \in Tokens |-> FALSE]

PartitionHead(m) == \A n \in Msgs : Order[n] < Order[m] => st[n] \in Terminal

Claim(m) ==
    /\ st[m] = "pending"
    /\ IF Mutation = "HeadPendingOnly"
          THEN \A n \in Msgs : Order[n] < Order[m] => st[n] # "pending"
          ELSE PartitionHead(m)
    /\ nextTok \in Tokens
    /\ st' = [st EXCEPT ![m] = "processing"]
    /\ tok' = [tok EXCEPT ![m] = nextTok]
    /\ att' = [att EXCEPT ![m] = @ + 1]
    /\ live' = [live EXCEPT ![m] = TRUE]
    /\ exec' = [exec EXCEPT ![nextTok] = [msg |-> m, phase |-> "run", outcome |-> "", att |-> att[m] + 1]]
    /\ nextTok' = nextTok + 1
    /\ held' = [held EXCEPT ![nextTok] = TRUE]
    /\ UNCHANGED <<ev, wrongRecovery>>

EvidenceProgress(m) ==
    /\ \E next \in CASE ev[m] = "none" -> {"live", "started", "waiting", "done", "permanent"}
                    [] ev[m] = "live" -> {"none", "started", "done"}
                    [] ev[m] = "waiting" -> {"started", "done", "permanent"}
                    [] ev[m] = "started" -> {"none", "waiting", "done", "permanent"}
                    [] ev[m] = "permanent" -> {"done"}
                    [] OTHER -> {} :
          ev' = [ev EXCEPT ![m] = next]
    /\ UNCHANGED <<rowVars, nextTok, exec, held, wrongRecovery>>

HandlerOutcomes(m) ==
    CASE ev[m] = "none" -> {"success", "failed", "permanent", "unknown"}
      [] ev[m] = "live" -> {"unknown"}
      [] ev[m] = "started" -> {"permanent", "unknown"}
      [] ev[m] = "waiting" -> {"failed", "permanent", "unknown"}
      [] ev[m] = "done" -> {"success", "failed", "permanent", "unknown"}
      [] ev[m] = "permanent" -> {"failed", "permanent", "unknown"}

HandlerDone(t) ==
    /\ exec[t].phase = "run"
    /\ \E o \in HandlerOutcomes(exec[t].msg) :
          exec' = [exec EXCEPT ![t].phase = "settle", ![t].outcome = o]
    /\ UNCHANGED <<rowVars, ev, nextTok, held, wrongRecovery>>

NotRun(t) ==
    /\ exec[t].phase = "run"
    /\ \E o \in {"unattempted", "stale"} :
          exec' = [exec EXCEPT ![t].phase = "settle", ![t].outcome = o]
    /\ UNCHANGED <<rowVars, ev, nextTok, held, wrongRecovery>>

ToPending(m, attempts) ==
    /\ st' = [st EXCEPT ![m] = "pending"]
    /\ tok' = [tok EXCEPT ![m] = 0]
    /\ live' = [live EXCEPT ![m] = FALSE]
    /\ att' = [att EXCEPT ![m] = attempts]

ToTerminal(m, status) ==
    /\ st' = [st EXCEPT ![m] = status]
    /\ tok' = [tok EXCEPT ![m] = 0]
    /\ live' = [live EXCEPT ![m] = FALSE]
    /\ UNCHANGED att

UnattemptedVerdicts(m) ==
    CASE ev[m] \in {"live", "started", "permanent"} -> {"pending", "manual_review"}
      [] ev[m] = "done" -> {"pending", "completed"}
      [] OTHER -> {"pending"}

EvidenceVerdict(m, stale) ==
    CASE ev[m] = "permanent" -> IF Mutation = "FailedAsDone" THEN "completed" ELSE "manual_review"
      [] ev[m] = "started" -> IF Mutation = "ReplayUnknown" THEN "pending" ELSE "manual_review"
      [] ev[m] = "waiting" /\ stale -> IF Mutation = "DropWaiting" THEN "completed" ELSE "manual_review"
      [] ev[m] = "waiting" /\ Mutation = "FinishWaiting" -> "completed"
      [] ev[m] = "done" \/ stale -> "completed"
      [] att[m] >= MaxAttempts /\ Mutation # "RetryExhausted" -> "manual_review"
      [] OTHER -> "pending"

Reconcile(m, stale) ==
    LET verdict == EvidenceVerdict(m, stale) IN
    /\ ev[m] # "live"
    /\ IF verdict = "pending" THEN ToPending(m, att[m]) ELSE ToTerminal(m, verdict)
    /\ wrongRecovery' = \/ (ev[m] \in {"started", "permanent"} /\ st'[m] # "manual_review")
                        \/ (ev[m] = "done" /\ st'[m] # "completed")
                        \/ (ev[m] = "none" /\ stale /\ st'[m] # "completed")
                        \/ (ev[m] = "waiting" /\ stale /\ st'[m] # "manual_review")
                        \/ (ev[m] \in {"none", "waiting"} /\ ~stale /\ att[m] >= MaxAttempts /\ st'[m] # "manual_review")
                        \/ (ev[m] \in {"none", "waiting"} /\ ~stale /\ att[m] < MaxAttempts /\ st'[m] # "pending")

Settle(t) ==
    LET m == exec[t].msg
        o == exec[t].outcome
        active == st[m] = "processing" /\ (live[m] \/ Mutation = "SettleExpired")
        owned == active /\ tok[m] = t
        allowed(skip) == active /\ (tok[m] = t \/ Mutation = skip)
        dead == o \in {"permanent", "unknown"} \/ (o = "failed" /\ exec[t].att >= MaxAttempts)
    IN
    /\ exec[t].phase = "settle"
    /\ exec' = [exec EXCEPT ![t].phase = "done"]
    /\ held' = [held EXCEPT ![t] = FALSE]
    /\ CASE o = "success" /\ allowed("CompleteWithoutToken") -> ToTerminal(m, "completed") /\ UNCHANGED wrongRecovery
          [] dead /\ allowed("ReviewWithoutToken") -> ToTerminal(m, "manual_review") /\ UNCHANGED wrongRecovery
          [] o = "failed" /\ ~dead /\ allowed("ReleaseWithoutToken") -> ToPending(m, att[m]) /\ UNCHANGED wrongRecovery
          [] o = "unattempted" /\ owned ->
                /\ \E verdict \in UnattemptedVerdicts(m) :
                      IF verdict = "pending"
                         THEN ToPending(m, IF att[m] > 0 THEN att[m] - 1 ELSE 0)
                         ELSE ToTerminal(m, verdict)
                /\ UNCHANGED wrongRecovery
          [] o = "stale" /\ owned /\ live[m] /\ ev[m] # "live" -> Reconcile(m, TRUE)
          [] OTHER -> UNCHANGED <<rowVars, wrongRecovery>>
    /\ expiredWrite' = (~live[m] /\ st[m] # st'[m])
    /\ UNCHANGED <<ev, nextTok>>

LeaseExpires(m) ==
    /\ st[m] = "processing"
    /\ live[m]
    /\ live' = [live EXCEPT ![m] = FALSE]
    /\ held' = [held EXCEPT ![tok[m]] = FALSE]
    /\ UNCHANGED <<st, tok, att, ev, nextTok, exec, wrongRecovery>>

RecoverExpired(m) ==
    /\ st[m] = "processing"
    /\ (~live[m] \/ Mutation = "RecoverLiveLease")
    /\ ev[m] # "live"
    /\ Reconcile(m, FALSE)
    /\ UNCHANGED <<ev, nextTok, exec, held>>

SweepStalePending(m) ==
    /\ st[m] = "pending"
    /\ ev[m] # "live"
    /\ Reconcile(m, TRUE)
    /\ UNCHANGED <<ev, nextTok, exec, held>>

Next ==
    \/ /\ \E m \in Msgs : Claim(m) \/ EvidenceProgress(m) \/ LeaseExpires(m) \/ RecoverExpired(m) \/ SweepStalePending(m)
       /\ UNCHANGED expiredWrite
    \/ /\ \E t \in Tokens : HandlerDone(t) \/ NotRun(t)
       /\ UNCHANGED expiredWrite
    \/ \E t \in Tokens : Settle(t)

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ st \in [Msgs -> Statuses]
    /\ tok \in [Msgs -> {0} \cup Tokens]
    /\ att \in [Msgs -> 0..4]
    /\ live \in [Msgs -> BOOLEAN]
    /\ ev \in [Msgs -> EvidenceValues]
    /\ nextTok \in 1..5
    /\ \A t \in Tokens :
          /\ exec[t].msg \in Msgs \cup {"none"}
          /\ exec[t].phase \in Phases
          /\ exec[t].outcome \in Outcomes
          /\ exec[t].att \in 0..4
    /\ held \in [Tokens -> BOOLEAN]
    /\ wrongRecovery \in BOOLEAN
    /\ expiredWrite \in BOOLEAN

ExpiredCannotSettle == ~expiredWrite

RecoveryRespectsEvidence == ~wrongRecovery

AttemptsBounded == \A m \in Msgs : att[m] <= MaxAttempts

ClaimFollowsPartitionOrder ==
    \A m \in Msgs : st[m] = "processing" => PartitionHead(m)

LiveClaimKeepsRow ==
    \A t \in Tokens : held[t] => st[exec[t].msg] = "processing" /\ tok[exec[t].msg] = t
====
