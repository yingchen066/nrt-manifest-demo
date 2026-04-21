# NRT Manifest Demo

Minimal Rust prototype for the Upwork brief `Rust based agentic inference engine for SLMs`.

This demo does not pretend to be a full inference runtime. It demonstrates the part of the spec that is strategically differentiated and feasible to show quickly:

- manifest-driven multi-model cluster definition
- resident vs standby vs remote placement
- weight-budget-aware promotion and demotion
- per-session KV budgeting with LRU eviction
- co-activation warming from router to specialists
- a tiny HTTP surface for cluster inspection and request tracing

## Why this demo

The attached product spec argues that the next runtime winner is not “faster single-model serving”, but a workload-aware runtime for many small models acting as an ensemble. This repo turns that idea into a working prototype:

- the `Manifest` is the source of truth
- the runtime reasons about the cluster, not a single model endpoint
- memory pressure is handled separately for weights and session KV state
- promotions and evictions are explicit and inspectable

## Project layout

- `src/manifest.rs`: line-oriented manifest parser
- `src/runtime.rs`: placement planner and request/session simulator
- `src/server.rs`: zero-dependency HTTP surface
- `demo/customer-support.nrt`: sample manifest based on the brief
- `demo/traffic.csv`: sample traffic

## Run it

```bash
cargo run -- plan demo/customer-support.nrt
cargo run -- simulate demo/customer-support.nrt demo/traffic.csv
cargo run -- serve demo/customer-support.nrt 127.0.0.1:8787
```

Then in another terminal:

```bash
curl http://127.0.0.1:8787/health
curl http://127.0.0.1:8787/cluster
curl "http://127.0.0.1:8787/trace?session_id=s6&intent=legal&tokens=144"
```

## Example trace

```text
Request session=s3 intent=legal tokens=64
  Router 'router' accepted request
  Co-activation warming primed specialist 'legal'
  Promoted 'legal' from standby to resident (900 MB)
  Session 's3' active on 'legal' (32 MB KV)
  Routed to specialist 'legal' via route_key 'legal'
  State after request: weights=4600 MB, kv=144 MB, active_sessions=3
```

## How this maps to the brief

### 1. Manifest as first-class object

The spec’s strongest idea is that the runtime should understand the ensemble. This demo makes the cluster definition the primary interface and lets the runtime manage placements and promotions from that declaration.

### 2. Tiered memory orchestration

The prototype splits memory into two buckets:

- resident weights consuming the weight budget
- active session KV consuming the active budget

That is the same separation the spec emphasizes, even though this prototype simulates the numbers rather than executing real kernels.

### 3. Co-activation warming

The router advertises which specialists tend to follow it. The runtime uses that hint during request simulation, which is the operational version of the spec’s “pre-warm likely next models” claim.

### 4. Honest scope

This repo does not fake CUDA, ANE, quantization, or real model execution. Those are the hard systems pieces for a later milestone. What it does prove is the control plane shape: manifest parsing, cluster scheduling, placement decisions, and runtime state transitions.

## Next steps to turn this into a real system

1. Replace the toy parser with a versioned manifest spec plus validation.
2. Add a real tokenizer/model abstraction and model metadata registry.
3. Plug in a CUDA backend first, then Metal/ANE profiling.
4. Separate the control plane from the execution plane so the scheduler can make placement decisions against real telemetry.
5. Expose an OpenAI-compatible `/v1/chat/completions` surface with manifest-aware routing behind it.

## Why Rust

Rust is the right language for the control plane and memory orchestration path:

- deterministic ownership around runtime state
- low overhead for hot scheduling paths
- easy to keep the control plane free of GC pauses
- clean FFI boundary later for CUDA/Metal kernels

## Status

This is a prototype built specifically to support an Upwork proposal. It is intentionally narrow, but it is runnable and demonstrates concrete architectural understanding of the brief.
