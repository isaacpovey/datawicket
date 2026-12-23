use std::fs;

use datawicket_aws::find_tool;
use datawicket_core::engine::EngineError;

use crate::{own_process::in_own_process, support::write_program};

const TOOL: &str = "datawicket-test-tool";

#[test]
fn finds_a_tool_on_the_path_and_then_where_installers_put_it() {
    in_own_process(
        "tool::finds_a_tool_on_the_path_and_then_where_installers_put_it",
        &[],
        async |home| {
            let error = EngineError::from(find_tool(TOOL).unwrap_err());
            assert_eq!(error, EngineError::MissingTool(TOOL));

            let [on_path, in_home] = ["bin", ".local/bin"].map(|place| home.join(place).join(TOOL));
            write_program(&in_home, "");
            assert_eq!(find_tool(TOOL).unwrap(), in_home);

            fs::create_dir_all(home.join("bin")).unwrap();
            fs::write(&on_path, "not a program").unwrap();
            assert_eq!(find_tool(TOOL).unwrap(), in_home);

            write_program(&on_path, "");
            assert_eq!(find_tool(TOOL).unwrap(), on_path);
        },
    );
}
