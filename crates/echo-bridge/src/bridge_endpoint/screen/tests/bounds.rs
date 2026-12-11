use super::*;

#[test]
fn the_configurations_stay_inside_port_os_bounds() {
    let faces = FacialExpressionConfiguration {
        supported_expressions: Expression::ALL.to_vec(),
    };
    for map in [false, true] {
        let components = generative_ui(map);
        // Every catalog component fits: none is dropped for the 32-component bound.
        assert_eq!(components.components.len(), NAMES.len() - usize::from(!map));
        assert_eq!(
            components.components.iter().any(|component| component.name == "Map"),
            map
        );
        assert!(components.within_bounds() && faces.within_bounds());
        let ui = Configuration::GenerativeUi(components.configuration());
        let all = [
            RouteInterface::new(GENERATIVE_UI, Some(ui)),
            RouteInterface::new(FACIAL_EXPRESSION, Some(Configuration::FacialExpression(faces.clone()))),
        ];
        let identity = wire::RouteIdentity {
            device_id: "5e1ec7ed-0000-4000-8000-00000000ec40",
            device_name: "Hall Echo",
            model: echo_contracts::endpoint::ECHO_MODEL,
        };
        assert!(wire::declaration_within_bounds(
            &wire::declaration(identity, &all),
            &all
        ));
    }
}
