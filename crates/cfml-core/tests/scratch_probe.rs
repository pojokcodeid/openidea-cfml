use cfml_core::lexer::lex;
use cfml_core::syntax::build_injections;

#[test]
fn probe_cfscript_concat() {
    let src = r#"component {
    textQuery = textQuery&"TTAMSHIFTDAILY.daytype daytype, TTAMSHIFTDAILY.overtimecode, ";
    textQuery = textQuery&" TTAMSHIFTDAILY.daytype daytype,
        FROM TTAMSHIFTDAILY, TTARSHIFTGROUPDAILY
        WHERE TTAMSHIFTDAILY.shiftdailycode = TTARSHIFTGROUPDAILY.shiftdailycode
        ORDER BY default_shift DESC, order_no ASC";
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    println!("CFSCRIPT inj: {inj:?}");
    println!("CFSCRIPT regions: {:?}", l.embedded_regions);
}

#[test]
fn probe_tag_mode() {
    let src = r#"<cfset textQuery = "SELECT a FROM b WHERE c = 1">
<cfset q = queryExecute("SELECT a FROM b WHERE c = 1")>
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    println!("TAG inj: {inj:?}");
    println!("TAG regions: {:?}", l.embedded_regions);
}
