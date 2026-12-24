mod golden;
mod registry;
mod resolve;

use chatbot_session::prompt::Store;

fn personas(default: &str, sosuke: &str, miku: &str) -> Store {
    let yaml = format!(
        "persona:\n  default:\n    anchor: {default:?}\n  sosuke:\n    anchor: {sosuke:?}\n  miku:\n    anchor: {miku:?}\n  mesugaki:\n    anchor: \"mesugaki\"\n"
    );
    Store::from_yaml(&yaml).expect("persona yaml")
}
