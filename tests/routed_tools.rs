use serde_json::{Value, json};
use tunemend::service::{
    Service, Status, advertised_schema, operation_group, surface_definitions, tool_definitions,
};

#[test]
fn every_operation_is_direct_or_discoverable_and_groups_refuse_cross_routing() {
    let root = std::env::temp_dir().join(format!("tunemend-routing-{}", std::process::id()));
    let mut service = Service::new(&root);
    let surface = surface_definitions();
    for operation in tool_definitions() {
        if let Some(group) = operation_group(operation.name) {
            assert!(surface.iter().any(|d| d.name == group));
            assert!(!surface.iter().any(|d| d.name == operation.name));
            let schema = service.call(
                group,
                json!({"operation":"describe","select":operation.name}),
            );
            assert_eq!(schema.status, Status::Ok);
            assert_eq!(
                schema.result["arguments_schema"],
                serde_json::to_value(operation.input_schema).unwrap()
            );
        } else {
            assert!(surface.iter().any(|d| d.name == operation.name));
        }
    }
    assert!(!root.exists(), "discovery must not create a workspace");
    let bad = service.call(
        "midi",
        json!({"operation":"export_sample","arguments":{"job_id":"bad"}}),
    );
    assert_eq!(bad.status, Status::Blocked);
    assert_eq!(bad.diagnostics[0].location, "/operation");
    assert!(!root.exists());
}

#[test]
fn routed_calls_keep_exact_job_replay_and_locate_invalid_arguments() {
    let root = std::env::temp_dir().join(format!("tunemend-route-replay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut service = Service::new(&root);
    let create = service.call(
        "create_project",
        json!({"job_id":"create","project":"test","timebase":{"kind":"music","ppq":480}}),
    );
    assert_eq!(create.status, Status::Ok, "{create:?}");
    let args = json!({"job_id":"brief","project":"test","brief":{"purpose":"quiet town"}});
    let direct = service.call("update_brief", args.clone());
    assert_eq!(direct.status, Status::Ok);
    let routed = service.call(
        "project",
        json!({"operation":"update_brief","arguments":args}),
    );
    assert!(routed.replayed);
    assert_eq!(routed.result, direct.result);
    assert_eq!(routed.job_id, direct.job_id);
    let bad = service.call(
        "project",
        json!({"operation":"update_brief","arguments":{"project":"test"}}),
    );
    assert_eq!(bad.status, Status::Blocked);
    assert_eq!(bad.diagnostics[0].location, "/arguments/job_id");
    drop(service);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_listing_stays_small_and_points_to_exact_input_types() {
    let root = std::env::temp_dir().join(format!("tunemend-listing-{}", std::process::id()));
    let mut service = Service::new(&root);
    let listed: usize = surface_definitions()
        .iter()
        .map(|d| d.name.len() + d.description.len() + advertised_schema(d).to_string().len())
        .sum();
    assert!(listed < 70_000, "the listing has {listed} bytes");

    let edit = tool_definitions()
        .into_iter()
        .find(|d| d.name == "edit_project")
        .unwrap();
    let short = advertised_schema(&edit);
    let exact = serde_json::to_value(&edit.input_schema).unwrap();
    assert_eq!(
        short["$defs"]["EditOperation"],
        exact["$defs"]["EditOperation"]
    );
    let catalog = service.call("project", json!({"operation": "describe"}));
    for entry in catalog.result["input_types"].as_array().unwrap() {
        let name = entry["select"].as_str().unwrap();
        let described = service.call("project", json!({"operation": "describe", "select": name}));
        let mut schema = described.result["schema"].clone();
        let definitions = schema["$defs"].take();
        schema.as_object_mut().unwrap().remove("$defs");
        if entry["used_by"] == "edit_project" {
            assert_eq!(schema, exact["$defs"][name], "{name}");
            assert_ne!(schema, short["$defs"][name], "{name}");
        }
        let text = described.result["schema"].to_string();
        for part in text.split("#/$defs/").skip(1) {
            let used = part.split('"').next().unwrap();
            assert!(definitions[used].is_object(), "{name} lacks {used}");
        }
    }
    assert!(!root.exists());
}

#[test]
fn every_listed_operation_is_connected() {
    let root = std::env::temp_dir().join(format!("tunemend-connected-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut service = Service::new(&root);
    for operation in tool_definitions() {
        // Values of the wrong type stop at the operation's own input check.
        let schema = serde_json::to_value(&operation.input_schema).unwrap();
        let mut arguments: serde_json::Map<String, Value> = schema["properties"]
            .as_object()
            .into_iter()
            .flat_map(|properties| properties.keys())
            .map(|name| (name.clone(), json!([[]])))
            .collect();
        if arguments.contains_key("job_id") {
            arguments.insert("job_id".into(), json!(operation.name));
        }
        let response = service.call(operation.name, Value::Object(arguments));
        assert!(
            !response.summary.contains("not connected") && !response.summary.contains("panic"),
            "{}: {response:?}",
            operation.name
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}
