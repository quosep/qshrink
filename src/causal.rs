//! Conservative backward causal-cone analysis for QCI 0.4 circuits.
//!
//! The analyzer identifies operations that may influence explicitly selected
//! quantum or classical outputs. Its reduced circuit is only a candidate:
//! callers must still validate semantic preservation with their FailureOracle.

use std::collections::HashSet;

use quosep_qci::{Circuit, Operation, ValidationError};
use thiserror::Error;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CausalConeOutputs {
    /// Quantum state wires whose final values are observable.
    pub qubits: Vec<u32>,
    /// Classical result bits whose final values are observable.
    pub clbits: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CausalConeLimitation {
    UnsupportedCircuitFeatures,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CausalCone {
    /// Operation indices in ascending circuit order.
    pub operations: Vec<usize>,
    /// Sorted quantum wires in the transitive dependency closure.
    pub qubits: Vec<u32>,
    /// Sorted classical wires in the transitive dependency closure.
    pub clbits: Vec<u32>,
    /// False means the analyzer encountered semantics it does not model.
    pub complete: bool,
    pub limitations: Vec<CausalConeLimitation>,
}

impl CausalCone {
    /// Build a candidate containing only operations in this cone.
    ///
    /// Register sizes and indices are intentionally preserved. This keeps
    /// output references stable and avoids silently changing circuit metadata.
    /// The caller must run its failure oracle before accepting the candidate.
    pub fn reduced_circuit(&self, circuit: &Circuit) -> Circuit {
        let keep: HashSet<usize> = self.operations.iter().copied().collect();
        let mut candidate = circuit.clone();
        candidate.operations = circuit
            .operations
            .iter()
            .enumerate()
            .filter(|(index, _)| keep.contains(index))
            .map(|(_, operation)| operation.clone())
            .collect();
        candidate
    }

    pub fn contains_operation(&self, index: usize) -> bool {
        self.operations.binary_search(&index).is_ok()
    }

    /// Return the operation indices shared by two output cones.
    ///
    /// Both operation lists are sorted by circuit order, so this is a linear
    /// merge rather than a hash-based allocation.
    pub fn shared_operations(&self, other: &Self) -> Vec<usize> {
        sorted_intersection(&self.operations, &other.operations)
    }

    /// Whether the two cones depend on at least one common operation.
    pub fn intersects(&self, other: &Self) -> bool {
        let (mut left, mut right) = (0, 0);
        while left < self.operations.len() && right < other.operations.len() {
            match self.operations[left].cmp(&other.operations[right]) {
                std::cmp::Ordering::Less => left += 1,
                std::cmp::Ordering::Greater => right += 1,
                std::cmp::Ordering::Equal => return true,
            }
        }
        false
    }

    /// Combine two cones into the conservative cone for their output union.
    ///
    /// The result is complete only when both inputs are complete. This method
    /// does not claim that either cone is independently sufficient for the
    /// other's outputs.
    pub fn union(&self, other: &Self) -> Self {
        let mut limitations = self.limitations.clone();
        for limitation in &other.limitations {
            if !limitations.contains(limitation) {
                limitations.push(limitation.clone());
            }
        }

        Self {
            operations: sorted_union(&self.operations, &other.operations),
            qubits: sorted_union(&self.qubits, &other.qubits),
            clbits: sorted_union(&self.clbits, &other.clbits),
            complete: self.complete && other.complete,
            limitations,
        }
    }
}

fn sorted_intersection(left: &[usize], right: &[usize]) -> Vec<usize> {
    let (mut i, mut j) = (0, 0);
    let mut result = Vec::new();
    while i < left.len() && j < right.len() {
        match left[i].cmp(&right[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                result.push(left[i]);
                i += 1;
                j += 1;
            }
        }
    }
    result
}

fn sorted_union<T: Copy + Ord>(left: &[T], right: &[T]) -> Vec<T> {
    let (mut i, mut j) = (0, 0);
    let mut result = Vec::with_capacity(left.len() + right.len());
    while i < left.len() && j < right.len() {
        match left[i].cmp(&right[j]) {
            std::cmp::Ordering::Less => {
                result.push(left[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                result.push(right[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                result.push(left[i]);
                i += 1;
                j += 1;
            }
        }
    }
    result.extend_from_slice(&left[i..]);
    result.extend_from_slice(&right[j..]);
    result
}

#[derive(Debug, Error)]
pub enum CausalConeError {
    #[error("invalid input circuit: {0}")]
    InvalidCircuit(#[from] ValidationError),
    #[error("output qubit {qubit} is outside 0..{count}")]
    OutputQubitOutOfRange { qubit: u32, count: u32 },
    #[error("output classical bit {bit} is outside 0..{count}")]
    OutputClbitOutOfRange { bit: u32, count: u32 },
}

/// Analyze the backward causal cone of explicitly selected outputs.
///
/// The analysis is conservative:
/// - any gate touching a live target or control becomes live, and all of its
///   operands become live;
/// - measurement links live classical outputs to their measured qubits;
/// - reset cuts dependencies on the pre-reset quantum state;
/// - barriers are retained when they touch a live wire;
/// - circuits declaring required or optional features are returned unchanged,
///   because feature-specific semantics are outside this analyzer's scope.
pub fn analyze_causal_cone(
    circuit: &Circuit,
    outputs: &CausalConeOutputs,
) -> Result<CausalCone, CausalConeError> {
    circuit.validate()?;

    for &qubit in &outputs.qubits {
        if qubit >= circuit.num_qubits {
            return Err(CausalConeError::OutputQubitOutOfRange {
                qubit,
                count: circuit.num_qubits,
            });
        }
    }
    for &bit in &outputs.clbits {
        if bit >= circuit.num_clbits {
            return Err(CausalConeError::OutputClbitOutOfRange {
                bit,
                count: circuit.num_clbits,
            });
        }
    }

    // Unknown feature semantics invalidate any attempt to prove an operation
    // irrelevant. Preserve the entire circuit rather than guessing.
    if !circuit.required_features.is_empty() || !circuit.optional_features.is_empty() {
        return Ok(CausalCone {
            operations: (0..circuit.operations.len()).collect(),
            qubits: (0..circuit.num_qubits).collect(),
            clbits: (0..circuit.num_clbits).collect(),
            complete: false,
            limitations: vec![CausalConeLimitation::UnsupportedCircuitFeatures],
        });
    }

    let mut live_qubits: HashSet<u32> = outputs.qubits.iter().copied().collect();
    let mut live_clbits: HashSet<u32> = outputs.clbits.iter().copied().collect();
    let mut cone_qubits: HashSet<u32> = live_qubits.clone();
    let mut cone_clbits: HashSet<u32> = live_clbits.clone();
    let mut included = Vec::new();

    for (index, operation) in circuit.operations.iter().enumerate().rev() {
        let is_live = match operation {
            Operation::Gate(gate) => {
                let touches_live = gate.targets.iter().any(|q| live_qubits.contains(q))
                    || gate
                        .controls
                        .iter()
                        .any(|control| live_qubits.contains(&control.qubit));
                if touches_live {
                    live_qubits.extend(gate.targets.iter().copied());
                    live_qubits.extend(gate.controls.iter().map(|control| control.qubit));
                    cone_qubits.extend(gate.targets.iter().copied());
                    cone_qubits.extend(gate.controls.iter().map(|control| control.qubit));
                }
                touches_live
            }
            Operation::Measure { qubit, target, .. } => {
                let classical_is_live = live_clbits.remove(target);
                let quantum_is_live = live_qubits.contains(qubit);
                if classical_is_live || quantum_is_live {
                    live_qubits.insert(*qubit);
                    cone_qubits.insert(*qubit);
                    cone_clbits.insert(*target);
                    // If the measured quantum wire itself is observable after
                    // measurement, conservatively retain the classical result too.
                    if quantum_is_live {
                        live_clbits.insert(*target);
                    }
                    true
                } else {
                    false
                }
            }
            Operation::Reset { qubit, .. } => {
                if live_qubits.contains(qubit) {
                    // Reset produces |0>, independent of the incoming state.
                    live_qubits.remove(qubit);
                    cone_qubits.insert(*qubit);
                    true
                } else {
                    false
                }
            }
            Operation::Barrier { qubits, .. } => {
                // QCI defines barriers as scheduling constraints with no
                // quantum-state effect. Retain a barrier when it constrains a
                // live wire, but do not turn its other operands into quantum
                // data dependencies.
                if qubits.is_empty() {
                    !live_qubits.is_empty()
                } else {
                    qubits.iter().any(|q| live_qubits.contains(q))
                }
            }
            Operation::IfElse { .. } => true,
        };

        if is_live {
            included.push(index);
        }
    }

    included.reverse();
    let mut qubits: Vec<_> = cone_qubits.into_iter().collect();
    let mut clbits: Vec<_> = cone_clbits.into_iter().collect();
    qubits.sort_unstable();
    clbits.sort_unstable();

    Ok(CausalCone {
        operations: included,
        qubits,
        clbits,
        complete: true,
        limitations: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use quosep_qci::{Control, Gate, GateOperation};

    #[test]
    fn backward_cone_tracks_entangling_and_control_dependencies() {
        let mut circuit = Circuit::new(3);
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::H, vec![0])));
        let mut cnot = GateOperation::new(Gate::X, vec![1]);
        cnot.controls.push(Control {
            qubit: 0,
            value: true,
        });
        circuit.operations.push(Operation::Gate(cnot));
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::H, vec![2])));

        let cone = analyze_causal_cone(
            &circuit,
            &CausalConeOutputs {
                qubits: vec![1],
                clbits: vec![],
            },
        )
        .unwrap();

        assert_eq!(cone.operations, vec![0, 1]);
        assert_eq!(cone.qubits, vec![0, 1]);
        assert!(cone.complete);
        assert_eq!(cone.reduced_circuit(&circuit).operations.len(), 2);
    }

    #[test]
    fn classical_output_tracks_measurement_and_quantum_predecessors() {
        let mut circuit = Circuit::new(2);
        circuit.num_clbits = 1;
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::H, vec![0])));
        circuit.operations.push(Operation::Measure {
            qubit: 0,
            target: 0,
            op_id: None,
        });
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::H, vec![1])));

        let cone = analyze_causal_cone(
            &circuit,
            &CausalConeOutputs {
                qubits: vec![],
                clbits: vec![0],
            },
        )
        .unwrap();

        assert_eq!(cone.operations, vec![0, 1]);
        assert_eq!(cone.qubits, vec![0]);
        assert_eq!(cone.clbits, vec![0]);
    }

    #[test]
    fn reset_cuts_pre_reset_quantum_dependencies() {
        let mut circuit = Circuit::new(1);
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::X, vec![0])));
        circuit.operations.push(Operation::Reset {
            qubit: 0,
            op_id: None,
        });
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::H, vec![0])));

        let cone = analyze_causal_cone(
            &circuit,
            &CausalConeOutputs {
                qubits: vec![0],
                clbits: vec![],
            },
        )
        .unwrap();

        assert_eq!(cone.operations, vec![1, 2]);
    }

    #[test]
    fn unsupported_feature_metadata_falls_back_to_the_entire_circuit() {
        let mut circuit = Circuit::new(2);
        circuit
            .required_features
            .push("dynamic.classical_if".into());
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::H, vec![0])));
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::X, vec![1])));

        let cone = analyze_causal_cone(
            &circuit,
            &CausalConeOutputs {
                qubits: vec![0],
                clbits: vec![],
            },
        )
        .unwrap();

        assert_eq!(cone.operations, vec![0, 1]);
        assert!(!cone.complete);
        assert_eq!(
            cone.limitations,
            vec![CausalConeLimitation::UnsupportedCircuitFeatures]
        );
    }

    #[test]
    fn cone_union_and_intersection_are_sorted_and_deduplicated() {
        let left = CausalCone {
            operations: vec![0, 2, 4],
            qubits: vec![0, 2],
            clbits: vec![1],
            complete: true,
            limitations: vec![],
        };
        let right = CausalCone {
            operations: vec![1, 2, 4, 5],
            qubits: vec![1, 2],
            clbits: vec![1, 3],
            complete: false,
            limitations: vec![CausalConeLimitation::UnsupportedCircuitFeatures],
        };

        assert_eq!(left.shared_operations(&right), vec![2, 4]);
        assert!(left.intersects(&right));
        let union = left.union(&right);
        assert_eq!(union.operations, vec![0, 1, 2, 4, 5]);
        assert_eq!(union.qubits, vec![0, 1, 2]);
        assert_eq!(union.clbits, vec![1, 3]);
        assert!(!union.complete);
        assert_eq!(
            union.limitations,
            vec![CausalConeLimitation::UnsupportedCircuitFeatures]
        );
    }

    #[test]
    fn disjoint_cones_do_not_intersect() {
        let left = CausalCone {
            operations: vec![0, 2],
            qubits: vec![0],
            clbits: vec![],
            complete: true,
            limitations: vec![],
        };
        let right = CausalCone {
            operations: vec![1, 3],
            qubits: vec![1],
            clbits: vec![],
            complete: true,
            limitations: vec![],
        };
        assert!(!left.intersects(&right));
        assert!(left.shared_operations(&right).is_empty());
    }

    #[test]
    fn later_measurement_overwrite_shadows_earlier_classical_write() {
        let mut circuit = Circuit::new(2);
        circuit.num_clbits = 1;
        circuit.operations.push(Operation::Measure {
            qubit: 0,
            target: 0,
            op_id: None,
        });
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::X, vec![1])));
        circuit.operations.push(Operation::Measure {
            qubit: 1,
            target: 0,
            op_id: None,
        });

        let cone = analyze_causal_cone(
            &circuit,
            &CausalConeOutputs {
                qubits: vec![],
                clbits: vec![0],
            },
        )
        .unwrap();

        assert_eq!(cone.operations, vec![1, 2]);
        assert_eq!(cone.qubits, vec![1]);
        assert_eq!(cone.clbits, vec![0]);
    }

    #[test]
    fn output_indices_are_validated() {
        let circuit = Circuit::new(1);
        assert!(matches!(
            analyze_causal_cone(
                &circuit,
                &CausalConeOutputs {
                    qubits: vec![1],
                    clbits: vec![],
                }
            ),
            Err(CausalConeError::OutputQubitOutOfRange { .. })
        ));
    }

    #[test]
    fn empty_barrier_is_retained_without_expanding_quantum_dependencies() {
        let mut circuit = Circuit::new(2);
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::H, vec![0])));
        circuit.operations.push(Operation::Barrier {
            qubits: vec![],
            op_id: None,
        });
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::X, vec![1])));

        let cone = analyze_causal_cone(
            &circuit,
            &CausalConeOutputs {
                qubits: vec![1],
                clbits: vec![],
            },
        )
        .unwrap();

        assert_eq!(cone.operations, vec![1, 2]);
        assert_eq!(cone.qubits, vec![1]);
    }

    #[test]
    fn partial_barrier_does_not_pull_in_unobserved_wire_operations() {
        let mut circuit = Circuit::new(3);
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::H, vec![0])));
        circuit.operations.push(Operation::Barrier {
            qubits: vec![0, 1],
            op_id: None,
        });
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::X, vec![1])));
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(Gate::Z, vec![2])));

        let cone = analyze_causal_cone(
            &circuit,
            &CausalConeOutputs {
                qubits: vec![1],
                clbits: vec![],
            },
        )
        .unwrap();

        assert_eq!(cone.operations, vec![1, 2]);
        assert_eq!(cone.qubits, vec![1]);
    }
}
