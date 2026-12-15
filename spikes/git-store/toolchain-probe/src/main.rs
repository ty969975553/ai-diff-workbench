use rusqlite::Connection;

fn main() {
    let conn = Connection::open_in_memory().expect("open sqlite");
    conn.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT); INSERT INTO t(v) VALUES('hi');").unwrap();
    let v: String = conn.query_row("SELECT v FROM t WHERE id=1", [], |r| r.get(0)).unwrap();
    let version: String = conn.query_row("SELECT sqlite_version()", [], |r| r.get(0)).unwrap();
    println!("sqlite_version={version} value={v}");

    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into()).expect("rust grammar");
    let tree = parser.parse("fn main() { let x = 1; }\n", None).expect("rust parse");
    println!("rust root={} children={}", tree.root_node().kind(), tree.root_node().child_count());

    let mut parser_c = tree_sitter::Parser::new();
    parser_c.set_language(&tree_sitter_c::LANGUAGE.into()).expect("c grammar");
    let tree_c = parser_c.parse("int main(void) { return 0; }\n", None).expect("c parse");
    println!("c root={} children={}", tree_c.root_node().kind(), tree_c.root_node().child_count());
}
