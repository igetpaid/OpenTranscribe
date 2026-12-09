// Separate console process for MCP clients (Claude Desktop, Cursor, ...).
// It talks stdio JSON-RPC and forwards calls to the pipe of the already
// running Open Transcribe — no second engine, no second model in VRAM.
#![cfg_attr(not(debug_assertions), windows_subsystem = "console")]

fn main() {
    open_transcribe_lib::mcp::run_stdio();
}
