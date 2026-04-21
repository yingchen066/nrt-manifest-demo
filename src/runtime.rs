use std::collections::{BTreeMap, HashMap};

use crate::manifest::{Manifest, ModelSpec, Tier};

#[derive(Clone, Debug)]
pub struct Request {
    pub session_id: String,
    pub intent: String,
    pub tokens: u32,
}

impl Request {
    pub fn new(session_id: &str, intent: &str, tokens: u32) -> Self {
        Self {
            session_id: session_id.to_string(),
            intent: intent.to_string(),
            tokens,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Runtime {
    manifest: Manifest,
    placement: BTreeMap<String, Placement>,
    sessions: HashMap<String, SessionState>,
    tick: u64,
    active_kv_budget_mb: u32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Placement {
    Resident,
    Standby,
    Remote,
}

#[derive(Clone, Debug)]
struct SessionState {
    model_id: String,
    kv_mb: u32,
    last_touched: u64,
}

impl Runtime {
    pub fn from_manifest(manifest: Manifest) -> Self {
        let mut runtime = Self {
            manifest,
            placement: BTreeMap::new(),
            sessions: HashMap::new(),
            tick: 0,
            active_kv_budget_mb: 0,
        };
        runtime.apply_initial_placement();
        let reserved_for_weights = runtime.weight_budget_mb();
        runtime.active_kv_budget_mb = runtime
            .manifest
            .gpu_budget_mb
            .saturating_sub(reserved_for_weights);
        runtime
    }

    pub fn describe_cluster(&self) -> String {
        let mut lines = vec![
            format!("Cluster: {}", self.manifest.cluster),
            format!(
                "GPU budget: {} MB  |  RAM budget: {} MB  |  KV budget: {} MB",
                self.manifest.gpu_budget_mb, self.manifest.ram_budget_mb, self.active_kv_budget_mb
            ),
            format!("Router: {}", self.manifest.router),
            "Placement plan:".to_string(),
        ];

        for model in &self.manifest.models {
            let placement = self
                .placement
                .get(&model.id)
                .copied()
                .unwrap_or(Placement::Standby);
            lines.push(format!(
                "  - {:<10} {:<8} {:>5} MB  priority={:?}  route_key={}  source={}",
                model.id,
                display_placement(placement),
                model.memory_mb,
                model.priority,
                model.route_key,
                model.source
            ));
        }

        lines.join("\n")
    }

    pub fn describe_runtime_state(&self) -> String {
        let mut lines = vec![
            "Runtime state:".to_string(),
            format!(
                "  Resident weight footprint: {} MB / {} MB",
                self.current_weight_usage_mb(),
                self.weight_budget_mb()
            ),
            format!(
                "  Active session KV footprint: {} MB / {} MB",
                self.current_active_kv_mb(),
                self.active_kv_budget_mb
            ),
        ];

        if self.sessions.is_empty() {
            lines.push("  Active sessions: none".to_string());
        } else {
            lines.push("  Active sessions:".to_string());
            let mut ordered: Vec<_> = self.sessions.iter().collect();
            ordered.sort_by_key(|(_, session)| session.last_touched);
            for (session_id, session) in ordered {
                lines.push(format!(
                    "    - {} -> {} ({} MB kv, tick {})",
                    session_id, session.model_id, session.kv_mb, session.last_touched
                ));
            }
        }
        lines.join("\n")
    }

    pub fn snapshot_json(&self) -> String {
        let placements = self
            .manifest
            .models
            .iter()
            .map(|model| {
                let placement = self
                    .placement
                    .get(&model.id)
                    .copied()
                    .unwrap_or(Placement::Standby);
                format!(
                    "{{\"id\":\"{}\",\"placement\":\"{}\",\"memory_mb\":{},\"route_key\":\"{}\"}}",
                    escape_json(&model.id),
                    display_placement(placement),
                    model.memory_mb,
                    escape_json(&model.route_key)
                )
            })
            .collect::<Vec<_>>()
            .join(",");

        let sessions = self
            .sessions
            .iter()
            .map(|(session_id, session)| {
                format!(
                    "{{\"session_id\":\"{}\",\"model_id\":\"{}\",\"kv_mb\":{},\"last_touched\":{}}}",
                    escape_json(session_id),
                    escape_json(&session.model_id),
                    session.kv_mb,
                    session.last_touched
                )
            })
            .collect::<Vec<_>>()
            .join(",");

        format!(
            "{{\"cluster\":\"{}\",\"gpu_budget_mb\":{},\"ram_budget_mb\":{},\"active_kv_budget_mb\":{},\"models\":[{}],\"sessions\":[{}]}}",
            escape_json(&self.manifest.cluster),
            self.manifest.gpu_budget_mb,
            self.manifest.ram_budget_mb,
            self.active_kv_budget_mb,
            placements,
            sessions
        )
    }

    pub fn simulate_request(&mut self, request: &Request) -> Result<String, String> {
        self.tick += 1;
        let router = self.find_model(&self.manifest.router)?.clone();
        let target = self.find_target_model(&request.intent)?.clone();
        let mut lines = vec![
            format!(
                "Request session={} intent={} tokens={}",
                request.session_id, request.intent, request.tokens
            ),
            format!("  Router '{}' accepted request", router.id),
        ];

        self.ensure_placement(&router.id, &mut lines)?;
        if router
            .co_activate
            .iter()
            .any(|model_id| model_id == &target.id)
        {
            lines.push(format!(
                "  Co-activation warming primed specialist '{}'",
                target.id
            ));
        }

        self.ensure_placement(&target.id, &mut lines)?;
        self.ensure_session(&request.session_id, &target.id, request.tokens, &mut lines)?;
        lines.push(format!(
            "  Routed to specialist '{}' via route_key '{}'",
            target.id, target.route_key
        ));
        lines.push(format!(
            "  State after request: weights={} MB, kv={} MB, active_sessions={}",
            self.current_weight_usage_mb(),
            self.current_active_kv_mb(),
            self.sessions.len()
        ));
        Ok(lines.join("\n"))
    }

    fn apply_initial_placement(&mut self) {
        let mut models = self.manifest.models.clone();
        models.sort_by(|left, right| {
            right
                .priority
                .cmp(&left.priority)
                .then_with(|| left.memory_mb.cmp(&right.memory_mb))
        });

        let mut used = 0;
        let weight_budget = self.weight_budget_mb();

        for model in &models {
            let placement = match model.tier {
                Tier::Remote => Placement::Remote,
                Tier::Resident if used + model.memory_mb <= weight_budget => {
                    used += model.memory_mb;
                    Placement::Resident
                }
                Tier::Resident | Tier::Standby => Placement::Standby,
            };
            self.placement.insert(model.id.clone(), placement);
        }

        if self.placement.get(&self.manifest.router) != Some(&Placement::Resident) {
            self.placement
                .insert(self.manifest.router.clone(), Placement::Resident);
        }
    }

    fn weight_budget_mb(&self) -> u32 {
        self.manifest.gpu_budget_mb.saturating_mul(70) / 100
    }

    fn current_weight_usage_mb(&self) -> u32 {
        self.manifest
            .models
            .iter()
            .filter(|model| self.placement.get(&model.id) == Some(&Placement::Resident))
            .map(|model| model.memory_mb)
            .sum()
    }

    fn current_active_kv_mb(&self) -> u32 {
        self.sessions.values().map(|session| session.kv_mb).sum()
    }

    fn find_model(&self, model_id: &str) -> Result<&ModelSpec, String> {
        self.manifest
            .models
            .iter()
            .find(|model| model.id == model_id)
            .ok_or_else(|| format!("unknown model '{model_id}'"))
    }

    fn find_target_model(&self, intent: &str) -> Result<&ModelSpec, String> {
        self.manifest
            .models
            .iter()
            .find(|model| model.route_key == intent)
            .ok_or_else(|| format!("no model declared for intent '{intent}'"))
    }

    fn ensure_placement(&mut self, model_id: &str, lines: &mut Vec<String>) -> Result<(), String> {
        let model = self.find_model(model_id)?.clone();
        let current = self
            .placement
            .get(model_id)
            .copied()
            .unwrap_or(Placement::Standby);

        match current {
            Placement::Resident => Ok(()),
            Placement::Remote => {
                lines.push(format!(
                    "  Model '{}' is remote; request would bridge to a hosted fallback",
                    model_id
                ));
                Ok(())
            }
            Placement::Standby => {
                if self.current_weight_usage_mb() + model.memory_mb > self.weight_budget_mb() {
                    self.demote_until_fit(model.memory_mb, lines)?;
                }

                if self.current_weight_usage_mb() + model.memory_mb > self.weight_budget_mb() {
                    lines.push(format!(
                        "  Warning: '{}' still exceeds resident weight budget; leaving on standby",
                        model_id
                    ));
                    return Ok(());
                }

                self.placement
                    .insert(model_id.to_string(), Placement::Resident);
                lines.push(format!(
                    "  Promoted '{}' from standby to resident ({} MB)",
                    model_id, model.memory_mb
                ));
                Ok(())
            }
        }
    }

    fn demote_until_fit(
        &mut self,
        required_mb: u32,
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        let mut candidates: Vec<ModelSpec> = self
            .manifest
            .models
            .iter()
            .filter(|model| {
                self.placement.get(&model.id) == Some(&Placement::Resident)
                    && model.id != self.manifest.router
            })
            .cloned()
            .collect();

        candidates.sort_by(|left, right| {
            left.priority
                .cmp(&right.priority)
                .then_with(|| right.memory_mb.cmp(&left.memory_mb))
        });

        while self.current_weight_usage_mb() + required_mb > self.weight_budget_mb() {
            let Some(candidate) = candidates.first().cloned() else {
                return Ok(());
            };
            candidates.remove(0);
            self.placement
                .insert(candidate.id.clone(), Placement::Standby);
            lines.push(format!(
                "  Demoted '{}' to standby to free {} MB",
                candidate.id, candidate.memory_mb
            ));
        }

        Ok(())
    }

    fn ensure_session(
        &mut self,
        session_id: &str,
        model_id: &str,
        tokens: u32,
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        let kv_mb = kv_cost_mb(tokens);
        while self.current_active_kv_mb() + kv_mb > self.active_kv_budget_mb {
            if !self.evict_lru(lines) {
                return Err("unable to free KV budget for request".to_string());
            }
        }

        self.sessions.insert(
            session_id.to_string(),
            SessionState {
                model_id: model_id.to_string(),
                kv_mb,
                last_touched: self.tick,
            },
        );

        let model = self.find_model(model_id)?;
        if active_sessions_for_model(&self.sessions, model_id) > model.max_active_sessions as usize
        {
            self.evict_model_lru(model_id, lines);
        }

        lines.push(format!(
            "  Session '{}' active on '{}' ({} MB KV)",
            session_id, model_id, kv_mb
        ));
        Ok(())
    }

    fn evict_lru(&mut self, lines: &mut Vec<String>) -> bool {
        let Some((session_id, session)) = self
            .sessions
            .iter()
            .min_by_key(|(_, session)| session.last_touched)
            .map(|(id, session)| (id.clone(), session.clone()))
        else {
            return false;
        };

        self.sessions.remove(&session_id);
        lines.push(format!(
            "  Evicted session '{}' from '{}' (freed {} MB KV)",
            session_id, session.model_id, session.kv_mb
        ));
        true
    }

    fn evict_model_lru(&mut self, model_id: &str, lines: &mut Vec<String>) {
        let candidate = self
            .sessions
            .iter()
            .filter(|(_, session)| session.model_id == model_id)
            .min_by_key(|(_, session)| session.last_touched)
            .map(|(id, session)| (id.clone(), session.clone()));

        if let Some((session_id, session)) = candidate {
            self.sessions.remove(&session_id);
            lines.push(format!(
                "  Per-model cap hit on '{}'; evicted session '{}' ({} MB KV)",
                model_id, session_id, session.kv_mb
            ));
        }
    }
}

fn kv_cost_mb(tokens: u32) -> u32 {
    let scaled = (tokens / 2).max(32);
    scaled.min(256)
}

fn active_sessions_for_model(sessions: &HashMap<String, SessionState>, model_id: &str) -> usize {
    sessions
        .values()
        .filter(|session| session.model_id == model_id)
        .count()
}

fn display_placement(placement: Placement) -> &'static str {
    match placement {
        Placement::Resident => "resident",
        Placement::Standby => "standby",
        Placement::Remote => "remote",
    }
}

fn escape_json(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use crate::manifest::parse_manifest;

    use super::*;

    #[test]
    fn plan_promotes_router() {
        let manifest = parse_manifest(
            "
            cluster: demo
            gpu_budget_mb: 4000
            ram_budget_mb: 16000
            router: router

            model router:
              source: hf://router
              tier: resident
              memory_mb: 1200
              priority: critical
              max_active_sessions: 16
              route_key: entry
              co_activate: billing

            model billing:
              source: hf://billing
              tier: resident
              memory_mb: 2400
              priority: high
              max_active_sessions: 8
              route_key: billing
            ",
        )
        .unwrap();

        let runtime = Runtime::from_manifest(manifest);
        assert!(runtime.describe_cluster().contains("router"));
    }

    #[test]
    fn simulate_evicts_when_kv_budget_fills() {
        let manifest = parse_manifest(
            "
            cluster: demo
            gpu_budget_mb: 1300
            ram_budget_mb: 4000
            router: router

            model router:
              source: hf://router
              tier: resident
              memory_mb: 400
              priority: critical
              max_active_sessions: 16
              route_key: entry
              co_activate: billing

            model billing:
              source: hf://billing
              tier: resident
              memory_mb: 500
              priority: high
              max_active_sessions: 8
              route_key: billing
            ",
        )
        .unwrap();

        let mut runtime = Runtime::from_manifest(manifest);
        let _ = runtime
            .simulate_request(&Request::new("a", "billing", 512))
            .unwrap();
        let output = runtime
            .simulate_request(&Request::new("b", "billing", 512))
            .unwrap();
        assert!(output.contains("Evicted session"));
    }
}
