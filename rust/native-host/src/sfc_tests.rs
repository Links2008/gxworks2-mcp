use super::*;
fn example() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/native-sequence.json")).unwrap()
}

#[test]
fn layout_preserves_transition_priority_and_jump_targets() {
    let g = graph(&example()).unwrap();
    assert_eq!(g.states, [0, 20, 21, 22, 30, 31]);
    assert_eq!(g.edges.len(), 8);
    assert_eq!(g.edges[1], (1, 1, 0));
    let steps = g.blocks[0]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "step")
        .count();
    assert_eq!(steps, 9);
}
#[test]
fn refuses_ambiguous_fields_invalid_rungs_and_excessively_nested_inputs() {
    for mode in 0..5 {
        let mut spec = example();
        match mode {
            0 => spec["parallel"] = true.into(),
            1 => spec["steps"][0]["actions"] = Value::Null,
            2 => spec["steps"][0]["transitions"][0]["priority"] = 1.into(),
            3 => spec["steps"][0]["actions"] = json!([{"out":"Y0\nOUT Y1"}]),
            _ => {
                let mut nested = json!("X0");
                for _ in 0..32 {
                    nested = json!({"and":[nested]});
                }
                spec["reset"] = nested;
            }
        }
        assert!(graph(&spec).is_err(), "accepted malformed input {mode}");
    }
}
#[test]
fn recovered_edges_require_continuity_and_the_requested_binding() {
    let g = Graph {
        states: vec![0],
        edges: vec![(0, 0, 0)],
        blocks: vec![],
        notes: BTreeMap::new(),
    };
    let mut cells = json!([{"x":0,"y":0,"type":26,"substep":0,"number":0,"result":1},
        {"x":0,"y":1,"number":0,"result":2},{"x":0,"y":2,"number":0,"branch":3,"result":3},
        {"x":0,"y":3,"type":15,"number":0,"result":1}]);
    verify_graph(&g, &cells).unwrap();
    cells.as_array_mut().unwrap().pop();
    assert!(verify_graph(&g, &cells).is_err());
}
