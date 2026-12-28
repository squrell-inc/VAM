//! Host-side HSP lifecycle hook dispatcher (OnRequest / OnComplete / OnResponse / OnPaused).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use vam_spec::v1::{
    ContextBlock, HookDisposition, HookPhase, Label, OnCompleteRequest, OnPausedRequest,
    OnRequestRequest, OnResponseRequest, OutputBlock, ResourceId, RunSpec, RunStatus,
};

use crate::error::OrchestratorError;
use crate::hsp::{HspClient, HspEndpoint};
use crate::hsp_registry::HspRegistry;
use crate::workflow::SqliteWorkflowStore;

pub const EVENT_HOOK_COMPLETED: &str = "vam.v1.hsp.hook.completed";
pub const EVENT_HOOK_DEGRADED: &str = "vam.v1.hsp.hook.degraded";
pub const EVENT_HOOK_FAILED: &str = "vam.v1.hsp.hook.failed";
/// A context block a broker sent that never reaches the prompt: `{broker_id, reason}`, no text.
pub const EVENT_CONTEXT_DROPPED: &str = "vam.v1.hsp.hook.context_dropped";
/// Most `content` bytes of context blocks one broker may put into a run's prompt (MPB-R7).
pub const MAX_CONTEXT_BYTES: usize = 1024;

/// Per-phase per-broker RPC budgets (overridable in tests).
#[derive(Debug, Clone)]
pub struct HookTimeouts {
    pub on_request: Duration,
    pub on_complete: Duration,
    pub on_response: Duration,
    pub on_paused: Duration,
}

impl Default for HookTimeouts {
    fn default() -> Self {
        Self {
            on_request: Duration::from_secs(30),
            on_complete: Duration::from_secs(60),
            on_response: Duration::from_secs(15),
            on_paused: Duration::from_secs(15),
        }
    }
}

/// A context block that passed the tier and size gates, with the broker it came from and the
/// trust tier the operator approved for that broker (never the tier the broker presented).
#[derive(Debug, Clone)]
pub struct HookBlock {
    pub broker_id: String,
    pub trust_tier: i32,
    pub block: ContextBlock,
}

/// Aggregated OnRequest dispatch outcome. `injected_context` holds only kept blocks: those of
/// `CORE` and `FIRST_PARTY` brokers, whole, within [`MAX_CONTEXT_BYTES`] per broker, in broker-id
/// order and, per broker, in the order the broker sent them (MPB-R6, R7).
#[derive(Debug, Clone, Default)]
pub struct OnRequestDispatchResult {
    pub injected_context: Vec<HookBlock>,
    pub aborted: bool,
    pub abort_reason: Option<String>,
}

/// Aggregated OnComplete dispatch outcome.
#[derive(Debug, Clone, Default)]
pub struct OnCompleteDispatchResult {
    pub retention_labels: Vec<Label>,
    pub aborted: bool,
    pub abort_reason: Option<String>,
}

/// Aggregated OnResponse dispatch outcome.
#[derive(Debug, Clone, Default)]
pub struct OnResponseDispatchResult {
    pub response_blocks: Vec<OutputBlock>,
    pub aborted: bool,
    pub abort_reason: Option<String>,
}

/// Aggregated OnPaused dispatch outcome. Notification only: callers keep the
/// run paused and the approval listed even when `aborted` is set.
#[derive(Debug, Clone, Default)]
pub struct OnPausedDispatchResult {
    pub aborted: bool,
    pub abort_reason: Option<String>,
}

#[derive(Clone)]
#[allow(clippy::enum_variant_names)] // variants mirror the On* hook RPC names
enum HookRequest {
    OnRequest(OnRequestRequest),
    OnComplete(OnCompleteRequest),
    OnResponse(OnResponseRequest),
    OnPaused(OnPausedRequest),
}

fn phase_name(phase: HookPhase) -> &'static str {
    match phase {
        HookPhase::OnRequest => "on_request",
        HookPhase::OnComplete => "on_complete",
        HookPhase::OnResponse => "on_response",
        HookPhase::OnPaused => "on_paused",
        HookPhase::Unspecified => "unspecified",
    }
}

#[derive(Clone)]
struct Participant {
    broker_id: String,
    endpoint: HspEndpoint,
    required: bool,
    /// The approval's `trust_tier` (operator-approved, not what the broker presents).
    trust_tier: i32,
    depends_on: Vec<String>,
    known_brokers: HashSet<String>,
}

/// Dispatches HSP lifecycle hooks across approved brokers ordered by `depends_on`.
pub struct HspHookDispatcher<'a> {
    store: &'a SqliteWorkflowStore,
    timeouts: HookTimeouts,
    /// Brokers whose `OnRequest` hook is not called.
    left_out: Vec<&'static str>,
}

impl<'a> HspHookDispatcher<'a> {
    pub fn new(store: &'a SqliteWorkflowStore) -> Self {
        Self {
            store,
            timeouts: HookTimeouts::default(),
            left_out: Vec::new(),
        }
    }

    /// Don't call the `OnRequest` hook of `brokers` (ME-R313). Their other hooks are called, and
    /// a broker that depends on one of them still is.
    pub fn leaving_out(mut self, brokers: Vec<&'static str>) -> Self {
        self.left_out = brokers;
        self
    }

    pub fn with_timeouts(mut self, timeouts: HookTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    pub async fn dispatch_on_request(
        &self,
        run_id: &str,
        session_id: &str,
        run_spec: Option<RunSpec>,
    ) -> Result<OnRequestDispatchResult, OrchestratorError> {
        let caller = crate::caller_context::stamp_caller_context(
            self.store,
            session_id,
            run_id,
            None,
            run_spec.as_ref(),
        )?;
        let request = HookRequest::OnRequest(OnRequestRequest {
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            run_spec,
            attachments: vec![],
            knowledge_refs: vec![],
            trace_context: Some(vam_telemetry::create_trace_context(Some(run_id), None)),
            caller_context: Some(caller.clone()),
        });
        let outcome = self
            .dispatch_phase(HookPhase::OnRequest, run_id, request, Some(caller))
            .await?;
        let mut result = OnRequestDispatchResult {
            aborted: outcome.aborted,
            abort_reason: outcome.abort_reason,
            ..Default::default()
        };
        if result.aborted {
            return Ok(result);
        }
        // Per broker, in broker-id order (completion order is not stable), blocks in sent order.
        let mut per_broker: std::collections::BTreeMap<String, Vec<ContextBlock>> =
            std::collections::BTreeMap::new();
        for (broker_id, item) in outcome.collected {
            if let CollectedPayload::InjectedContext(blocks) = item {
                per_broker.entry(broker_id).or_default().extend(blocks);
            }
        }
        for (broker_id, blocks) in per_broker {
            let blocks: Vec<ContextBlock> = blocks
                .into_iter()
                .filter(|b| !b.content.trim().is_empty())
                .collect();
            if blocks.is_empty() {
                continue;
            }
            // The tier is the approval's: the operator decided it, the broker cannot claim one.
            let trust_tier = outcome.tiers.get(&broker_id).copied().unwrap_or(0);
            if !tier_may_inject(trust_tier) {
                emit_context_dropped(self.store, run_id, &broker_id, "tier")?;
                continue;
            }
            let (kept, dropped) = cap_blocks(blocks);
            if dropped {
                emit_context_dropped(self.store, run_id, &broker_id, "size")?;
            }
            result
                .injected_context
                .extend(kept.into_iter().map(|block| HookBlock {
                    broker_id: broker_id.clone(),
                    trust_tier,
                    block,
                }));
        }
        Ok(result)
    }

    pub async fn dispatch_on_complete(
        &self,
        run_id: &str,
        session_id: &str,
        status: RunStatus,
    ) -> Result<OnCompleteDispatchResult, OrchestratorError> {
        let caller = crate::caller_context::stamp_caller_context(
            self.store, session_id, run_id, None, None,
        )?;
        let request = HookRequest::OnComplete(OnCompleteRequest {
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            status: Some(status),
            output_artifacts: vec![],
            trace_context: Some(vam_telemetry::create_trace_context(Some(run_id), None)),
            caller_context: Some(caller.clone()),
        });
        let outcome = self
            .dispatch_phase(HookPhase::OnComplete, run_id, request, Some(caller))
            .await?;
        let mut result = OnCompleteDispatchResult {
            aborted: outcome.aborted,
            abort_reason: outcome.abort_reason,
            ..Default::default()
        };
        for (_, item) in outcome.collected {
            if let CollectedPayload::RetentionLabels(labels) = item {
                result.retention_labels.extend(labels);
            }
        }
        Ok(result)
    }

    pub async fn dispatch_on_response(
        &self,
        run_id: &str,
        session_id: &str,
        status: RunStatus,
        agent_output: Vec<OutputBlock>,
    ) -> Result<OnResponseDispatchResult, OrchestratorError> {
        let caller = crate::caller_context::stamp_caller_context(
            self.store, session_id, run_id, None, None,
        )?;
        let request = HookRequest::OnResponse(OnResponseRequest {
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            status: Some(status),
            agent_output,
            trace_context: Some(vam_telemetry::create_trace_context(Some(run_id), None)),
            caller_context: Some(caller.clone()),
        });
        let outcome = self
            .dispatch_phase(HookPhase::OnResponse, run_id, request, Some(caller))
            .await?;
        let mut result = OnResponseDispatchResult {
            aborted: outcome.aborted,
            abort_reason: outcome.abort_reason,
            ..Default::default()
        };
        for (_, item) in outcome.collected {
            if let CollectedPayload::ResponseBlocks(blocks) = item {
                result.response_blocks.extend(blocks);
            }
        }
        Ok(result)
    }

    pub async fn dispatch_on_paused(
        &self,
        run_id: &str,
        session_id: &str,
        approval_request_id: &str,
        tool_name: &str,
        reason: &str,
    ) -> Result<OnPausedDispatchResult, OrchestratorError> {
        let caller = crate::caller_context::stamp_caller_context(
            self.store, session_id, run_id, None, None,
        )?;
        let request = HookRequest::OnPaused(OnPausedRequest {
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            approval_request_id: if approval_request_id.is_empty() {
                None
            } else {
                Some(ResourceId {
                    urn: approval_request_id.to_string(),
                })
            },
            tool_name: tool_name.to_string(),
            reason: reason.to_string(),
            trace_context: Some(vam_telemetry::create_trace_context(Some(run_id), None)),
            caller_context: Some(caller.clone()),
        });
        let outcome = self
            .dispatch_phase(HookPhase::OnPaused, run_id, request, Some(caller))
            .await?;
        Ok(OnPausedDispatchResult {
            aborted: outcome.aborted,
            abort_reason: outcome.abort_reason,
        })
    }

    async fn dispatch_phase(
        &self,
        phase: HookPhase,
        run_id: &str,
        request: HookRequest,
        caller: Option<vam_spec::v1::CallerContext>,
    ) -> Result<PhaseOutcome, OrchestratorError> {
        let participants = self.collect_participants(phase)?;
        if participants.is_empty() {
            return Ok(PhaseOutcome::default());
        }
        let tiers: HashMap<String, i32> = participants
            .iter()
            .map(|p| (p.broker_id.clone(), p.trust_tier))
            .collect();

        let waves = match build_waves(&participants) {
            Ok(waves) => waves,
            Err(errors) => {
                let mut drop_ids = HashSet::new();
                for err in &errors {
                    let phase_str = phase_name(phase);
                    let _ = vam_telemetry::VamMetricsRegistry::global().record_counter(
                        vam_telemetry::METRIC_HSP_HOOK_FAILURES_TOTAL,
                        1,
                        &[("hook_type", phase_str), ("broker_id", &err.broker_id)],
                    );
                    emit_hook_event(self.store, run_id, &err.broker_id, phase, err.disposition)?;
                    if err.aborts {
                        return Ok(PhaseOutcome {
                            aborted: true,
                            abort_reason: Some(err.reason.clone()),
                            ..Default::default()
                        });
                    }
                    drop_ids.insert(err.broker_id.clone());
                }
                let remaining: Vec<Participant> = participants
                    .into_iter()
                    .filter(|p| !drop_ids.contains(&p.broker_id))
                    .collect();
                if remaining.is_empty() {
                    return Ok(PhaseOutcome::default());
                }
                build_waves(&remaining).map_err(|more| {
                    OrchestratorError::Hsp(format!(
                        "hook depends_on unresolved after degrade: {}",
                        more.into_iter()
                            .map(|e| e.reason)
                            .collect::<Vec<_>>()
                            .join("; ")
                    ))
                })?
            }
        };

        let budget = self.budget_for(phase);
        let mut outcome = PhaseOutcome {
            tiers,
            ..Default::default()
        };

        let phase_str = phase_name(phase);
        let metrics = vam_telemetry::VamMetricsRegistry::global();
        let registry = HspRegistry::new(self.store);
        for wave in waves {
            let wave_start = std::time::Instant::now();
            // Parallel within a wave; await all before the next wave.
            let mut join_set = tokio::task::JoinSet::new();
            for participant in wave {
                let admit_result =
                    registry.admit_hook(&participant.broker_id, phase, caller.as_ref());
                let store_endpoint = participant.endpoint.clone();
                let broker_id = participant.broker_id.clone();
                let required = participant.required;
                let req = request.clone();
                join_set.spawn(async move {
                    run_broker_hook(
                        admit_result,
                        store_endpoint,
                        broker_id,
                        required,
                        phase,
                        budget,
                        req,
                    )
                    .await
                });
            }

            while let Some(joined) = join_set.join_next().await {
                let broker_outcome = joined
                    .map_err(|err| OrchestratorError::Hsp(format!("hook task join: {err}")))?;
                emit_hook_event(
                    self.store,
                    run_id,
                    &broker_outcome.broker_id,
                    phase,
                    broker_outcome.disposition,
                )?;
                if broker_outcome.disposition != AuditDisposition::Ok || broker_outcome.aborts {
                    let _ = metrics.record_counter(
                        vam_telemetry::METRIC_HSP_HOOK_FAILURES_TOTAL,
                        1,
                        &[
                            ("hook_type", phase_str),
                            ("broker_id", &broker_outcome.broker_id),
                        ],
                    );
                }
                if let Some(payload) = broker_outcome.collected {
                    outcome
                        .collected
                        .push((broker_outcome.broker_id.clone(), payload));
                }
                if broker_outcome.aborts {
                    outcome.aborted = true;
                    outcome.abort_reason = Some(broker_outcome.reason.unwrap_or_else(|| {
                        format!(
                            "required hook failed for broker {}",
                            broker_outcome.broker_id
                        )
                    }));
                    // Cancel remaining tasks in this wave.
                    join_set.abort_all();
                    while join_set.join_next().await.is_some() {}
                    let wave_duration_ms = wave_start.elapsed().as_secs_f64() * 1000.0;
                    let _ = metrics.record_histogram(
                        vam_telemetry::METRIC_HSP_HOOK_WAVE_DURATION_MS,
                        wave_duration_ms,
                        &[("hook_type", phase_str)],
                    );
                    return Ok(outcome);
                }
            }

            let wave_duration_ms = wave_start.elapsed().as_secs_f64() * 1000.0;
            let _ = metrics.record_histogram(
                vam_telemetry::METRIC_HSP_HOOK_WAVE_DURATION_MS,
                wave_duration_ms,
                &[("hook_type", phase_str)],
            );
        }

        Ok(outcome)
    }

    fn collect_participants(
        &self,
        phase: HookPhase,
    ) -> Result<Vec<Participant>, OrchestratorError> {
        let phase_i32 = phase as i32;
        let enabled = self.store.list_enabled_hsp_broker_ids()?;
        let known: HashSet<String> = enabled.iter().cloned().collect();
        let mut participants = Vec::new();

        for broker_id in enabled {
            let Some(approval) = self.store.get_hsp_broker_approval(&broker_id)? else {
                continue;
            };
            if !approval.enabled {
                continue;
            }
            if phase == HookPhase::OnRequest && self.left_out.contains(&broker_id.as_str()) {
                continue;
            }
            let Some(endpoint) = self.store.get_hsp_broker_endpoint(&broker_id)? else {
                continue;
            };
            let Some(hook) = approval
                .manifest
                .hooks
                .iter()
                .find(|h| h.phase == phase_i32)
            else {
                continue;
            };
            participants.push(Participant {
                broker_id,
                endpoint,
                required: hook.required,
                trust_tier: approval.manifest.trust_tier,
                depends_on: approval.manifest.depends_on.clone(),
                known_brokers: known.clone(),
            });
        }
        Ok(participants)
    }

    fn budget_for(&self, phase: HookPhase) -> Duration {
        match phase {
            HookPhase::OnRequest => self.timeouts.on_request,
            HookPhase::OnComplete => self.timeouts.on_complete,
            HookPhase::OnResponse => self.timeouts.on_response,
            HookPhase::OnPaused => self.timeouts.on_paused,
            HookPhase::Unspecified => self.timeouts.on_request,
        }
    }
}

/// Dispatch `on_paused` after the run is `PAUSED` and `vam.v1.hitl.paused`
/// has been written. The latest pending approval for the run supplies the
/// tool name and request id. Hook failure is returned to the caller; it does
/// not remove the approval.
pub async fn notify_run_paused(
    store: &SqliteWorkflowStore,
    run_id: &str,
    session_id: &str,
) -> Result<OnPausedDispatchResult, OrchestratorError> {
    let pending = store.list_published_approvals()?;
    let approval = pending.iter().rev().find(|row| row.run_id == run_id);
    let request_id = approval.map(|row| row.request_id.as_str()).unwrap_or("");
    let tool_name = approval.map(|row| row.tool_name.as_str()).unwrap_or("");
    let reason = approval
        .map(|row| row.approval_message.as_str())
        .filter(|message| !message.is_empty())
        .unwrap_or("run paused for human approval");
    HspHookDispatcher::new(store)
        .dispatch_on_paused(run_id, session_id, request_id, tool_name, reason)
        .await
}

#[derive(Debug)]
struct DagParticipantError {
    broker_id: String,
    disposition: AuditDisposition,
    aborts: bool,
    reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuditDisposition {
    Ok,
    Degraded,
    Failed,
}

impl AuditDisposition {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Degraded => "degraded",
            Self::Failed => "failed",
        }
    }

    fn event_type(self) -> &'static str {
        match self {
            Self::Ok => EVENT_HOOK_COMPLETED,
            Self::Degraded => EVENT_HOOK_DEGRADED,
            Self::Failed => EVENT_HOOK_FAILED,
        }
    }
}

fn build_waves(
    participants: &[Participant],
) -> Result<Vec<Vec<Participant>>, Vec<DagParticipantError>> {
    let ids: HashSet<&str> = participants.iter().map(|p| p.broker_id.as_str()).collect();
    let mut errors = Vec::new();

    let mut edges: HashMap<String, Vec<String>> = HashMap::new();
    let mut indegree: HashMap<String, usize> = HashMap::new();
    for p in participants {
        indegree.entry(p.broker_id.clone()).or_insert(0);
        for dep in &p.depends_on {
            if !p.known_brokers.contains(dep) {
                errors.push(DagParticipantError {
                    broker_id: p.broker_id.clone(),
                    disposition: if p.required {
                        AuditDisposition::Failed
                    } else {
                        AuditDisposition::Degraded
                    },
                    aborts: p.required,
                    reason: format!("unknown depends_on broker '{dep}'"),
                });
                continue;
            }
            if !ids.contains(dep.as_str()) {
                continue;
            }
            edges
                .entry(dep.clone())
                .or_default()
                .push(p.broker_id.clone());
            *indegree.entry(p.broker_id.clone()).or_insert(0) += 1;
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let by_id: HashMap<&str, &Participant> = participants
        .iter()
        .map(|p| (p.broker_id.as_str(), p))
        .collect();

    let mut ready: Vec<String> = indegree
        .iter()
        .filter(|(_, deg)| **deg == 0)
        .map(|(id, _)| id.clone())
        .collect();
    ready.sort();

    let mut waves = Vec::new();
    let mut visited = 0usize;
    let mut queue: VecDeque<String> = ready.into();

    while !queue.is_empty() {
        let mut wave_ids: Vec<String> = queue.drain(..).collect();
        wave_ids.sort();
        let mut next_ready = Vec::new();
        let mut wave = Vec::with_capacity(wave_ids.len());
        for id in &wave_ids {
            visited += 1;
            if let Some(p) = by_id.get(id.as_str()) {
                wave.push((*p).clone());
            }
            if let Some(dependents) = edges.get(id) {
                for dep in dependents {
                    if let Some(deg) = indegree.get_mut(dep) {
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            next_ready.push(dep.clone());
                        }
                    }
                }
            }
        }
        waves.push(wave);
        next_ready.sort();
        queue.extend(next_ready);
    }

    if visited != participants.len() {
        let mut cycle_errors = Vec::new();
        for p in participants {
            if indegree.get(&p.broker_id).copied().unwrap_or(0) > 0 {
                cycle_errors.push(DagParticipantError {
                    broker_id: p.broker_id.clone(),
                    disposition: if p.required {
                        AuditDisposition::Failed
                    } else {
                        AuditDisposition::Degraded
                    },
                    aborts: p.required,
                    reason: "depends_on cycle detected".into(),
                });
            }
        }
        return Err(cycle_errors);
    }

    Ok(waves)
}

#[derive(Default)]
struct PhaseOutcome {
    aborted: bool,
    abort_reason: Option<String>,
    /// What each broker answered, with the broker's id.
    collected: Vec<(String, CollectedPayload)>,
    /// The approved trust tier of each participating broker.
    tiers: HashMap<String, i32>,
}

enum CollectedPayload {
    InjectedContext(Vec<ContextBlock>),
    RetentionLabels(Vec<Label>),
    ResponseBlocks(Vec<OutputBlock>),
    Paused,
}

struct BrokerHookOutcome {
    broker_id: String,
    disposition: AuditDisposition,
    aborts: bool,
    reason: Option<String>,
    collected: Option<CollectedPayload>,
}

async fn run_broker_hook(
    admit_result: Result<(), OrchestratorError>,
    endpoint: HspEndpoint,
    broker_id: String,
    required: bool,
    phase: HookPhase,
    budget: Duration,
    request: HookRequest,
) -> BrokerHookOutcome {
    if let Err(err) = admit_result {
        // MPB-R8: a not-required OnRequest hook that admission refuses degrades; every other
        // hook keeps today's abort.
        let degrades = !required && phase == HookPhase::OnRequest;
        return BrokerHookOutcome {
            broker_id,
            disposition: if degrades {
                AuditDisposition::Degraded
            } else {
                AuditDisposition::Failed
            },
            aborts: !degrades,
            reason: Some(err.to_string()),
            collected: None,
        };
    }

    let mut client = HspClient::new(endpoint).with_timeout(budget);
    let rpc_result = match request {
        HookRequest::OnRequest(req) => client.on_request(req).await.map(|resp| RpcMapped {
            error: resp.error.is_some(),
            disposition: resp.disposition,
            collected: CollectedPayload::InjectedContext(resp.injected_context),
        }),
        HookRequest::OnComplete(req) => client.on_complete(req).await.map(|resp| RpcMapped {
            error: resp.error.is_some(),
            disposition: resp.disposition,
            collected: CollectedPayload::RetentionLabels(resp.retention_labels),
        }),
        HookRequest::OnResponse(req) => client.on_response(req).await.map(|resp| RpcMapped {
            error: resp.error.is_some(),
            disposition: resp.disposition,
            collected: CollectedPayload::ResponseBlocks(resp.response_blocks),
        }),
        HookRequest::OnPaused(req) => client.on_paused(req).await.map(|resp| RpcMapped {
            error: resp.error.is_some(),
            disposition: resp.disposition,
            collected: CollectedPayload::Paused,
        }),
    };

    match rpc_result {
        Ok(mapped) => map_rpc_mapped(&broker_id, required, phase, mapped),
        Err(err) => map_transport_error(&broker_id, required, err),
    }
}

struct RpcMapped {
    error: bool,
    disposition: i32,
    collected: CollectedPayload,
}

fn map_rpc_mapped(
    broker_id: &str,
    required: bool,
    phase: HookPhase,
    mapped: RpcMapped,
) -> BrokerHookOutcome {
    if mapped.error {
        // MPB-R8: an `error` from a not-required OnRequest hook degrades and takes no block; an
        // explicit FAIL disposition (below) and every other phase keep today's abort.
        let degrades = !required && phase == HookPhase::OnRequest;
        return BrokerHookOutcome {
            broker_id: broker_id.to_string(),
            disposition: if degrades {
                AuditDisposition::Degraded
            } else {
                AuditDisposition::Failed
            },
            aborts: !degrades,
            reason: Some(format!("hook error from broker {broker_id}")),
            collected: None,
        };
    }

    let disposition =
        HookDisposition::try_from(mapped.disposition).unwrap_or(HookDisposition::Unspecified);
    match disposition {
        HookDisposition::Ok | HookDisposition::Unspecified => BrokerHookOutcome {
            broker_id: broker_id.to_string(),
            disposition: AuditDisposition::Ok,
            aborts: false,
            reason: None,
            collected: Some(mapped.collected),
        },
        HookDisposition::Degraded => BrokerHookOutcome {
            broker_id: broker_id.to_string(),
            disposition: AuditDisposition::Degraded,
            aborts: false,
            reason: None,
            collected: Some(mapped.collected),
        },
        HookDisposition::Fail => BrokerHookOutcome {
            broker_id: broker_id.to_string(),
            disposition: AuditDisposition::Failed,
            aborts: true,
            reason: Some(format!("hook FAIL disposition from broker {broker_id}")),
            collected: None,
        },
    }
}

fn map_transport_error(
    broker_id: &str,
    required: bool,
    err: OrchestratorError,
) -> BrokerHookOutcome {
    let unreachable = is_unreachable_or_timeout(&err);
    if required {
        BrokerHookOutcome {
            broker_id: broker_id.to_string(),
            disposition: AuditDisposition::Failed,
            aborts: true,
            reason: Some(err.to_string()),
            collected: None,
        }
    } else if unreachable {
        BrokerHookOutcome {
            broker_id: broker_id.to_string(),
            disposition: AuditDisposition::Degraded,
            aborts: false,
            reason: Some(err.to_string()),
            collected: None,
        }
    } else {
        // Optional non-timeout RPC error → DEGRADED and continue.
        BrokerHookOutcome {
            broker_id: broker_id.to_string(),
            disposition: AuditDisposition::Degraded,
            aborts: false,
            reason: Some(err.to_string()),
            collected: None,
        }
    }
}

fn is_unreachable_or_timeout(err: &OrchestratorError) -> bool {
    match err {
        OrchestratorError::Hsp(message) => {
            message.contains("timed out")
                || message.contains("uds connect failed")
                || message.contains("tcp connect failed")
                || message.contains("Unavailable")
                || message.contains("client is not connected")
        }
        _ => false,
    }
}

/// Context from these tiers may reach the prompt; operator, third-party and unspecified never.
fn tier_may_inject(tier: i32) -> bool {
    tier == vam_spec::v1::TrustTier::Core as i32
        || tier == vam_spec::v1::TrustTier::FirstParty as i32
}

/// Whole blocks in the order sent while their `content` fits [`MAX_CONTEXT_BYTES`] in total;
/// the first block that does not fit, and every block after it, is dropped. Never cuts a block.
fn cap_blocks(blocks: Vec<ContextBlock>) -> (Vec<ContextBlock>, bool) {
    let mut total = 0usize;
    let mut kept = Vec::with_capacity(blocks.len());
    let mut dropped = false;
    for block in blocks {
        if dropped || total + block.content.len() > MAX_CONTEXT_BYTES {
            dropped = true;
            continue;
        }
        total += block.content.len();
        kept.push(block);
    }
    (kept, dropped)
}

/// `vam.v1.hsp.hook.context_dropped` `{broker_id, reason}`: no text, once per broker and reason.
fn emit_context_dropped(
    store: &SqliteWorkflowStore,
    run_id: &str,
    broker_id: &str,
    reason: &str,
) -> Result<(), OrchestratorError> {
    let payload = serde_json::json!({"broker_id": broker_id, "reason": reason}).to_string();
    store.append_outbox_event(run_id, EVENT_CONTEXT_DROPPED, &payload)
}

fn emit_hook_event(
    store: &SqliteWorkflowStore,
    run_id: &str,
    broker_id: &str,
    phase: HookPhase,
    disposition: AuditDisposition,
) -> Result<(), OrchestratorError> {
    let phase_str = phase_name(phase);
    let payload = serde_json::json!({
        "broker_id": broker_id,
        "phase": phase_str,
        "disposition": disposition.as_str(),
    })
    .to_string();
    store.append_outbox_event(run_id, disposition.event_type(), &payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hsp_echo::{spawn_scripted_hook_unix, ScriptedHookBehavior, ScriptedHookBroker};
    use vam_spec::v1::{CapabilityManifest, HookParticipation, RegisterRequest, ToolExport};

    fn manifest(broker_id: &str, tier: i32, required: bool) -> CapabilityManifest {
        CapabilityManifest {
            broker_id: broker_id.to_string(),
            trust_tier: tier,
            secret_bindings: vec![],
            egress_domains: vec![],
            hooks: vec![HookParticipation {
                phase: HookPhase::OnRequest as i32,
                required,
            }],
            tools: vec![ToolExport {
                tool_name: "echo.ping".to_string(),
                side_effect: 0,
                required_secrets: vec![],
                destination_policy: Default::default(),
                effect: None,
            }],
            depends_on: vec![],
            labels: Default::default(),
            identity_requirement: None,
            run_request_permission: None,
            notification_channel: None,
        }
    }

    /// An approved, registered broker answering `behavior` on a Unix socket.
    async fn broker(
        store: &SqliteWorkflowStore,
        dir: &std::path::Path,
        broker_id: &str,
        tier: i32,
        required: bool,
        behavior: ScriptedHookBehavior,
    ) {
        let sock = dir.join(format!("{broker_id}.sock"));
        let scripted = ScriptedHookBroker::default().with_on_request(behavior);
        let (_path, handle) = spawn_scripted_hook_unix(sock.clone(), scripted).unwrap();
        // The listener lives as long as the test process; the join handle is not awaited.
        std::mem::forget(handle);
        let manifest = manifest(broker_id, tier, required);
        store.upsert_hsp_broker_approval(&manifest).unwrap();
        let mut client = HspClient::connect_with_timeout(
            HspEndpoint::Unix(sock),
            std::time::Duration::from_secs(2),
        )
        .await
        .unwrap();
        HspRegistry::new(store)
            .register_admitted(
                &mut client,
                RegisterRequest {
                    broker_id: broker_id.to_string(),
                    broker_version: "m6".to_string(),
                    manifest: Some(manifest),
                },
            )
            .await
            .unwrap();
    }

    fn block(content: &str) -> ContextBlock {
        ContextBlock {
            content: content.to_string(),
            citations: vec![],
            source_file: None,
        }
    }

    fn run(store: &SqliteWorkflowStore, run_id: &str) {
        store
            .create_run(&ResourceId {
                urn: run_id.to_string(),
            })
            .unwrap();
    }

    fn events(store: &SqliteWorkflowStore, run_id: &str, kind: &str) -> Vec<serde_json::Value> {
        store
            .read_outbox_for_run(run_id, 0)
            .unwrap()
            .into_iter()
            .filter(|e| e.event_type == kind)
            .map(|e| serde_json::from_str(&e.payload).unwrap())
            .collect()
    }

    async fn on_request(store: &SqliteWorkflowStore, run_id: &str) -> OnRequestDispatchResult {
        HspHookDispatcher::new(store)
            .dispatch_on_request(run_id, "sess-1", None)
            .await
            .unwrap()
    }

    #[test]
    fn only_core_and_first_party_tiers_may_inject() {
        assert!(tier_may_inject(1));
        assert!(tier_may_inject(2));
        for tier in [0, 3, 4, -1, 99] {
            assert!(!tier_may_inject(tier), "tier {tier}");
        }
    }

    #[tokio::test]
    async fn blocks_keep_their_broker() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        // Registered in reverse id order: the result is in broker-id order all the same.
        broker(
            &store,
            dir.path(),
            "vam.b",
            2,
            false,
            ScriptedHookBehavior::Blocks(vec![block("b1"), block("b2")]),
        )
        .await;
        broker(
            &store,
            dir.path(),
            "vam.a",
            2,
            false,
            ScriptedHookBehavior::Ok {
                context: Some(block("a1")),
            },
        )
        .await;
        run(&store, "urn:vam:run:local.vam.dev/acme/run-1");
        let result = on_request(&store, "urn:vam:run:local.vam.dev/acme/run-1").await;
        let got: Vec<(&str, i32, &str)> = result
            .injected_context
            .iter()
            .map(|b| (b.broker_id.as_str(), b.trust_tier, b.block.content.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![("vam.a", 2, "a1"), ("vam.b", 2, "b1"), ("vam.b", 2, "b2")]
        );
        assert!(events(
            &store,
            "urn:vam:run:local.vam.dev/acme/run-1",
            EVENT_CONTEXT_DROPPED
        )
        .is_empty());
    }

    #[tokio::test]
    async fn operator_and_third_party_context_never_reaches_the_prompt() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        // Operator tier reaches the broker over a Unix socket; its block is dropped by tier.
        broker(
            &store,
            dir.path(),
            "vam.op",
            3,
            false,
            ScriptedHookBehavior::Ok {
                context: Some(block("operator text")),
            },
        )
        .await;
        broker(
            &store,
            dir.path(),
            "vam.ok",
            2,
            false,
            ScriptedHookBehavior::Ok {
                context: Some(block("first-party text")),
            },
        )
        .await;
        // A third-party broker cannot be dialed over a Unix socket (vsock required): admission
        // refuses it, so it degrades and never contributes a block either.
        store
            .upsert_hsp_broker_approval(&manifest("vam.third", 4, false))
            .unwrap();
        store
            .set_hsp_broker_endpoint(
                "vam.third",
                &HspEndpoint::Unix(dir.path().join("none.sock")),
            )
            .unwrap();
        run(&store, "urn:vam:run:local.vam.dev/acme/run-1");
        let result = on_request(&store, "urn:vam:run:local.vam.dev/acme/run-1").await;
        assert!(!result.aborted);
        let ids: Vec<&str> = result
            .injected_context
            .iter()
            .map(|b| b.broker_id.as_str())
            .collect();
        assert_eq!(ids, vec!["vam.ok"]);
        let dropped = events(
            &store,
            "urn:vam:run:local.vam.dev/acme/run-1",
            EVENT_CONTEXT_DROPPED,
        );
        assert_eq!(
            dropped,
            vec![serde_json::json!({"broker_id": "vam.op", "reason": "tier"})]
        );
        // The event carries no text.
        assert!(!store
            .read_outbox_for_run("urn:vam:run:local.vam.dev/acme/run-1", 0)
            .unwrap()
            .iter()
            .any(|e| e.event_type == EVENT_CONTEXT_DROPPED && e.payload.contains("operator text")));
    }

    #[tokio::test]
    async fn context_over_1_kb_drops_whole_blocks() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let blocks = vec![
            block(&"a".repeat(600)),
            block(&"b".repeat(424)), // 1024 in total: fits exactly
            block("c"),              // one byte over
            block("d"),              // after a drop nothing more is kept
        ];
        broker(
            &store,
            dir.path(),
            "vam.a",
            2,
            false,
            ScriptedHookBehavior::Blocks(blocks),
        )
        .await;
        // Another broker has its own 1 KB.
        broker(
            &store,
            dir.path(),
            "vam.b",
            2,
            false,
            ScriptedHookBehavior::Ok {
                context: Some(block(&"z".repeat(1024))),
            },
        )
        .await;
        run(&store, "urn:vam:run:local.vam.dev/acme/run-1");
        let result = on_request(&store, "urn:vam:run:local.vam.dev/acme/run-1").await;
        let sizes: Vec<(&str, usize)> = result
            .injected_context
            .iter()
            .map(|b| (b.broker_id.as_str(), b.block.content.len()))
            .collect();
        assert_eq!(sizes, vec![("vam.a", 600), ("vam.a", 424), ("vam.b", 1024)]);
        assert_eq!(
            events(
                &store,
                "urn:vam:run:local.vam.dev/acme/run-1",
                EVENT_CONTEXT_DROPPED
            ),
            vec![serde_json::json!({"broker_id": "vam.a", "reason": "size"})]
        );
    }

    #[tokio::test]
    async fn a_single_block_over_1_kb_is_dropped() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        broker(
            &store,
            dir.path(),
            "vam.a",
            2,
            false,
            ScriptedHookBehavior::Ok {
                context: Some(block(&"x".repeat(1025))),
            },
        )
        .await;
        run(&store, "urn:vam:run:local.vam.dev/acme/run-1");
        let result = on_request(&store, "urn:vam:run:local.vam.dev/acme/run-1").await;
        assert!(result.injected_context.is_empty(), "a block is never cut");
        assert!(!result.aborted);
        assert_eq!(
            events(
                &store,
                "urn:vam:run:local.vam.dev/acme/run-1",
                EVENT_CONTEXT_DROPPED
            ),
            vec![serde_json::json!({"broker_id": "vam.a", "reason": "size"})]
        );
    }

    #[tokio::test]
    async fn optional_on_request_error_degrades_and_continues() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        broker(
            &store,
            dir.path(),
            "vam.a",
            2,
            false,
            ScriptedHookBehavior::ErrorSet,
        )
        .await;
        run(&store, "urn:vam:run:local.vam.dev/acme/run-1");
        let result = on_request(&store, "urn:vam:run:local.vam.dev/acme/run-1").await;
        assert!(
            !result.aborted,
            "a not-required hook that answers error degrades"
        );
        assert!(result.injected_context.is_empty());
        let degraded = events(
            &store,
            "urn:vam:run:local.vam.dev/acme/run-1",
            EVENT_HOOK_DEGRADED,
        );
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0]["broker_id"], "vam.a");
        assert_eq!(degraded[0]["phase"], "on_request");
        // A required hook with `error`, and an explicit FAIL, still abort.
        let store = SqliteWorkflowStore::in_memory().unwrap();
        broker(
            &store,
            dir.path(),
            "vam.r",
            2,
            true,
            ScriptedHookBehavior::ErrorSet,
        )
        .await;
        run(&store, "urn:vam:run:local.vam.dev/acme/run-2");
        assert!(
            on_request(&store, "urn:vam:run:local.vam.dev/acme/run-2")
                .await
                .aborted
        );
        let store = SqliteWorkflowStore::in_memory().unwrap();
        broker(
            &store,
            dir.path(),
            "vam.f",
            2,
            false,
            ScriptedHookBehavior::Fail,
        )
        .await;
        run(&store, "urn:vam:run:local.vam.dev/acme/run-3");
        assert!(
            on_request(&store, "urn:vam:run:local.vam.dev/acme/run-3")
                .await
                .aborted,
            "FAIL stays a veto"
        );
    }

    #[tokio::test]
    async fn optional_on_request_admit_refusal_degrades() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        // Third-party over a Unix socket: admission refuses ("vsock required").
        store
            .upsert_hsp_broker_approval(&manifest("vam.t", 4, false))
            .unwrap();
        store
            .set_hsp_broker_endpoint("vam.t", &HspEndpoint::Unix(dir.path().join("none.sock")))
            .unwrap();
        run(&store, "urn:vam:run:local.vam.dev/acme/run-1");
        let result = on_request(&store, "urn:vam:run:local.vam.dev/acme/run-1").await;
        assert!(!result.aborted);
        assert!(result.injected_context.is_empty());
        assert_eq!(
            events(
                &store,
                "urn:vam:run:local.vam.dev/acme/run-1",
                EVENT_HOOK_DEGRADED
            )
            .len(),
            1
        );
        // The same refusal on a required hook aborts as before.
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store
            .upsert_hsp_broker_approval(&manifest("vam.t", 4, true))
            .unwrap();
        store
            .set_hsp_broker_endpoint("vam.t", &HspEndpoint::Unix(dir.path().join("none.sock")))
            .unwrap();
        run(&store, "urn:vam:run:local.vam.dev/acme/run-2");
        assert!(
            on_request(&store, "urn:vam:run:local.vam.dev/acme/run-2")
                .await
                .aborted
        );
    }

    #[tokio::test]
    async fn other_brokers_are_still_asked() {
        const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-1";
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        for (broker_id, content) in [("vam.memory", "pinned"), ("vam.other", "other")] {
            broker(
                &store,
                dir.path(),
                broker_id,
                2,
                true,
                ScriptedHookBehavior::Blocks(vec![block(content)]),
            )
            .await;
        }
        // A broker that depends on the one left out is still called.
        let mut other = manifest("vam.other", 2, true);
        other.depends_on = vec!["vam.memory".to_string()];
        store.upsert_hsp_broker_approval(&other).unwrap();
        run(&store, RUN);

        let result = HspHookDispatcher::new(&store)
            .leaving_out(vec!["vam.memory"])
            .dispatch_on_request(RUN, "sess-1", None)
            .await
            .unwrap();
        assert!(!result.aborted, "{:?}", result.abort_reason);
        let got: Vec<&str> = result
            .injected_context
            .iter()
            .map(|b| b.broker_id.as_str())
            .collect();
        assert_eq!(got, ["vam.other"]);
        // Nothing was asked of the broker that was left out, so nothing is recorded for it.
        assert!(store
            .read_outbox_for_run(RUN, 0)
            .unwrap()
            .iter()
            .all(|e| !e.payload.contains("vam.memory")));

        // Control: both are asked when none is left out.
        assert_eq!(on_request(&store, RUN).await.injected_context.len(), 2);
    }
}
