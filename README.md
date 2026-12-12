# Quosep QShrink

QShrink minimizes QCI circuits while preserving a caller-defined failure oracle. It has an opt-in proof-aware reduction family backed by the shared QProof catalog, including single-qubit identities (T/Tdg included) and controlled-SWAP cancellation in arbitrary unitary-only QCI circuit contexts. These rewrites remain separate from ordinary deletion and still require the failure oracle to reproduce FAIL.

## Current status

QShrink targets the QCI SemVer 0.4.0 straight-line model. Circuit fingerprints use version 2 and include both numeric and symbolic parameter representations. QCI symbolic parameters are preserved by deletion-based shrinking; proof rewrites remain unavailable for circuits requiring `parameters.symbolic` until the proof context is extended.

A sample regression fixture is available at [fixtures/differential/qsim-injected-mismatch.toml](fixtures/differential/qsim-injected-mismatch.toml).

The implementation targets the QCI SemVer 0.4.0 straight-line core:

- `Gate`
- `Measure`
- `Reset`
- `Barrier`
- Numeric and typed symbolic gate parameters

It provides sequential oracle evaluation, operation/range deletion, unused-qubit removal, optional QProof-backed exact-equivalence rewrites, QShrink-SemVer-governed SHA-256 circuit fingerprints, optional trace output, call/time budgets, cooperative cancellation, and explicit 1-minimal versus incomplete status. Proof rewrites are disabled by default and can be enabled with `config.operators.proof_rewrites = true`; their trace and result metadata record the QProof catalog/source revision, stable rule ID, and context theorem reference. The result also reports whether the complete circuit was inside the currently verified proof context. Its property-based test generator exercises Gate, Measure, Reset, and Barrier circuits. A dev-only QSim integration test adapts the seeded trajectory reference and CPU stabilizer backend to normalized outcome distributions, detects a deterministic test-injected mismatch, and passes that oracle to QShrink; the production crate still has no QSim dependency. The test loads a TOML regression fixture containing the original and expected-minimal QCI circuits, seed, oracle settings, and pinned tool revisions.

QShrink does not execute circuits. The caller supplies a `FailureOracle`; QShrink does not depend on QSim. The proof-rewrite implementation is pinned to QProof source revision `ab57a6214adc27a521a86d876da8633cdd6f3dc3`.

## Example

```rust
use quosep_qci::{Circuit, Gate, GateOperation, Operation};
use quosep_qshrink::{shrink, OracleOutcome, ShrinkConfig, ShrinkRequest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
let mut circuit = Circuit::new(1);
circuit.operations.push(Operation::Gate(GateOperation::new(Gate::H, vec![0])));
circuit.operations.push(Operation::Gate(GateOperation::new(Gate::T, vec![0])));

let mut oracle = |candidate: &Circuit| {
    if candidate.operations.iter().any(|op| matches!(
        op,
        Operation::Gate(gate) if gate.gate == Gate::T
    )) {
        OracleOutcome::Fail
    } else {
        OracleOutcome::Pass
    }
};

let result = shrink(ShrinkRequest {
    circuit: &circuit,
    oracle: &mut oracle,
    config: ShrinkConfig::default(),
    cancellation: None,
})?;

assert_eq!(result.circuit.operations.len(), 1);
Ok(())
}
```


## Causal cone analysis

QShrink exposes a conservative backward causal-cone analyzer for explicitly selected
quantum and classical outputs. It follows gate targets and controls, connects
measurement results to their measured qubits, and treats reset as a dependency
boundary because the post-reset state is independent of the incoming state.
Barriers that touch a live wire are retained as scheduling constraints, but
their other operands do not become quantum-state dependencies: QCI barriers
have no effect on the ideal state or measurement distribution. Empty barriers
are treated as applying to all declared qubits for retention purposes.

```rust
use quosep_qci::Circuit;
use quosep_qshrink::causal::CausalConeOutputs;
use quosep_qshrink::{shrink_with_causal_cone, OracleOutcome, ShrinkConfig, ShrinkRequest};

let circuit = Circuit::new(2);
let mut oracle = |_candidate: &Circuit| OracleOutcome::Fail;
let result = shrink_with_causal_cone(
    ShrinkRequest {
        circuit: &circuit,
        oracle: &mut oracle,
        config: ShrinkConfig::default(),
        cancellation: None,
    },
    &CausalConeOutputs {
        qubits: vec![0],
        clbits: vec![],
    },
)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

The returned operation indices are in circuit order. `reduced_circuit` preserves
register sizes and indices, removing only operations outside the selected cone.
For separately analyzed outputs, `CausalCone::shared_operations` and
`CausalCone::intersects` expose common dependencies, while `CausalCone::union`
combines sorted operation and wire sets without duplicates. A union is marked
complete only when every input cone is complete.

Circuits with required or optional feature metadata fall back to the complete
circuit and report `complete = false`. This is an analysis result, not a proof
that a reduction preserves a caller's failure condition: candidates must still
be evaluated by the configured `FailureOracle` before acceptance.

## Validation

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets
```

A `OneMinimal` result means every enabled atomic reduction from the final circuit was checked and rejected by the configured oracle. It does not mean globally minimum. If a budget, cancellation, or unresolved inconclusive observation prevents full verification, the result is `Incomplete`.


QShrink currently rejects circuits containing QCI operation blocks (`dynamic.classical_if`). Its deletion and proof-rewrite operators do not yet preserve branch reachability or classical-condition semantics. The public circuit fingerprint does include the full block arena.
