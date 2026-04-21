#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub cluster: String,
    pub gpu_budget_mb: u32,
    pub ram_budget_mb: u32,
    pub router: String,
    pub models: Vec<ModelSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: String,
    pub source: String,
    pub tier: Tier,
    pub memory_mb: u32,
    pub max_active_sessions: u32,
    pub priority: Priority,
    pub route_key: String,
    pub co_activate: Vec<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Tier {
    Resident,
    Standby,
    Remote,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Low,
    Normal,
    High,
    Critical,
}

pub fn parse_manifest(input: &str) -> Result<Manifest, String> {
    let mut cluster = None;
    let mut gpu_budget_mb = None;
    let mut ram_budget_mb = None;
    let mut router = None;
    let mut models = Vec::new();
    let mut current_model: Option<ModelSpec> = None;

    for (index, raw_line) in input.lines().enumerate() {
        let line_number = index + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        if let Some(rest) = line.strip_prefix("cluster:") {
            cluster = Some(rest.trim().to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("gpu_budget_mb:") {
            gpu_budget_mb = Some(parse_u32(rest.trim(), "gpu_budget_mb", line_number)?);
            continue;
        }
        if let Some(rest) = line.strip_prefix("ram_budget_mb:") {
            ram_budget_mb = Some(parse_u32(rest.trim(), "ram_budget_mb", line_number)?);
            continue;
        }
        if let Some(rest) = line.strip_prefix("router:") {
            router = Some(rest.trim().to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("model ") {
            if let Some(model) = current_model.take() {
                models.push(validate_model(model)?);
            }
            let id = rest
                .strip_suffix(':')
                .ok_or_else(|| format!("line {line_number}: model declarations must end with ':'"))?
                .trim()
                .to_string();
            current_model = Some(ModelSpec {
                id,
                source: String::new(),
                tier: Tier::Standby,
                memory_mb: 0,
                max_active_sessions: 4,
                priority: Priority::Normal,
                route_key: String::new(),
                co_activate: Vec::new(),
            });
            continue;
        }

        let model = current_model
            .as_mut()
            .ok_or_else(|| format!("line {line_number}: expected top-level key or model block"))?;

        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("line {line_number}: expected 'key: value'"))?;
        let value = value.trim();
        match key.trim() {
            "source" => model.source = value.to_string(),
            "tier" => model.tier = parse_tier(value, line_number)?,
            "memory_mb" => model.memory_mb = parse_u32(value, "memory_mb", line_number)?,
            "max_active_sessions" => {
                model.max_active_sessions = parse_u32(value, "max_active_sessions", line_number)?
            }
            "priority" => model.priority = parse_priority(value, line_number)?,
            "route_key" => model.route_key = value.to_string(),
            "co_activate" => {
                model.co_activate = value
                    .split(',')
                    .map(|item| item.trim())
                    .filter(|item| !item.is_empty())
                    .map(|item| item.to_string())
                    .collect();
            }
            other => {
                return Err(format!(
                    "line {line_number}: unsupported model field '{other}'"
                ));
            }
        }
    }

    if let Some(model) = current_model.take() {
        models.push(validate_model(model)?);
    }

    let manifest = Manifest {
        cluster: cluster.ok_or_else(|| "manifest missing cluster".to_string())?,
        gpu_budget_mb: gpu_budget_mb.ok_or_else(|| "manifest missing gpu_budget_mb".to_string())?,
        ram_budget_mb: ram_budget_mb.ok_or_else(|| "manifest missing ram_budget_mb".to_string())?,
        router: router.ok_or_else(|| "manifest missing router".to_string())?,
        models,
    };

    if manifest.models.is_empty() {
        return Err("manifest must declare at least one model".to_string());
    }
    if !manifest
        .models
        .iter()
        .any(|model| model.id == manifest.router)
    {
        return Err(format!(
            "router '{}' was not declared as a model",
            manifest.router
        ));
    }

    Ok(manifest)
}

fn validate_model(model: ModelSpec) -> Result<ModelSpec, String> {
    if model.source.is_empty() {
        return Err(format!("model '{}' missing source", model.id));
    }
    if model.memory_mb == 0 && model.tier != Tier::Remote {
        return Err(format!(
            "model '{}' must set memory_mb when tier is resident or standby",
            model.id
        ));
    }
    if model.route_key.is_empty() {
        return Err(format!("model '{}' missing route_key", model.id));
    }
    Ok(model)
}

fn parse_u32(value: &str, field: &str, line_number: usize) -> Result<u32, String> {
    value
        .parse::<u32>()
        .map_err(|_| format!("line {line_number}: field '{field}' must be an unsigned integer"))
}

fn parse_tier(value: &str, line_number: usize) -> Result<Tier, String> {
    match value {
        "resident" => Ok(Tier::Resident),
        "standby" => Ok(Tier::Standby),
        "remote" => Ok(Tier::Remote),
        _ => Err(format!(
            "line {line_number}: tier must be one of resident|standby|remote"
        )),
    }
}

fn parse_priority(value: &str, line_number: usize) -> Result<Priority, String> {
    match value {
        "low" => Ok(Priority::Low),
        "normal" => Ok(Priority::Normal),
        "high" => Ok(Priority::High),
        "critical" => Ok(Priority::Critical),
        _ => Err(format!(
            "line {line_number}: priority must be one of low|normal|high|critical"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manifest() {
        let manifest = parse_manifest(
            "
            cluster: demo
            gpu_budget_mb: 18000
            ram_budget_mb: 32000
            router: router

            model router:
              source: hf://router
              tier: resident
              memory_mb: 1200
              priority: critical
              max_active_sessions: 16
              route_key: entry
              co_activate: billing, technical

            model billing:
              source: hf://billing
              tier: standby
              memory_mb: 900
              priority: high
              max_active_sessions: 8
              route_key: billing
            ",
        )
        .expect("manifest parses");

        assert_eq!(manifest.cluster, "demo");
        assert_eq!(manifest.models.len(), 2);
        assert_eq!(manifest.router, "router");
        assert_eq!(
            manifest.models[0].co_activate,
            vec!["billing".to_string(), "technical".to_string()]
        );
    }
}
