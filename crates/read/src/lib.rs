pub mod decode;
pub mod html;
pub mod image;
pub mod json;
pub mod kind;
pub mod notebook;
pub mod pdf;

fn fence(code: &str, shortest: usize) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or_default();
    "`".repeat(shortest.max(longest + 1))
}
