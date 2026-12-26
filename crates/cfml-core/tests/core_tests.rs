use cfml_core::catalog::{CfmlEngine, catalog};
use cfml_core::features::{
    CompletionOptions, DiagnosticOptions, build_docblock_for_line, build_workspace_cfc, complete,
    compute_code_map_stats, diagnostics, diagnostics_with_options, document_links, find_definition,
    find_matching_tag, glob_match, hover, inlay_hints, parse_tag_patterns, path_to_cfc_package,
    signature_help, toggle_comment_edit,
};
use cfml_core::lexer::{TokenCategory, lex};
use cfml_core::parser::parse;
use cfml_core::syntax::{build_folds, build_highlights, build_injections, build_outline};
use cfml_core::{LineIndex, TextPos, TextSpan};

#[test]
fn embedded_cfdocs_loads_tags_and_functions() {
    let cat = catalog();
    assert!(cat.entries.len() > 900);
    let cfquery = cat.get_tag("cfquery").expect("cfquery tag");
    assert!(cfquery.is_tag());
    assert!(cfquery.params.iter().any(|p| p.name == "datasource"));
    let arr_append = cat.get_function("arrayAppend").expect("arrayAppend fn");
    assert!(arr_append.is_function());
    assert_eq!(arr_append.returns, "boolean");
    assert!(!cat.get_member_functions("append").is_empty());
}

#[test]
fn lexes_template_with_sql_js_css_injections_and_cfscript() {
    let src = r##"<!--- Header comment --->
<cfquery name="qUsers" datasource="app">
    SELECT id, name FROM users WHERE id = <cfqueryparam value="#url.id#" cfsqltype="cf_sql_integer">
</cfquery>
<cfscript>
    function greet(required string name) {
        return "Hello #arguments.name#";
    }
</cfscript>
<style>.btn { color: #ff6600; }</style>
<script>console.log("hi");</script>
"##;
    let l = lex(src, false);
    assert!(!l.is_script_file);
    let hl = build_highlights(&l);
    assert!(hl.windows(2).all(|w| w[0].range.end <= w[1].range.start));
    assert!(hl
        .iter()
        .all(|t| src.is_char_boundary(t.range.start) && src.is_char_boundary(t.range.end)));

    let inj = build_injections(src, &l);
    let langs: Vec<_> = inj.iter().map(|i| i.language).collect();
    assert!(langs.contains(&"sql"));
    assert!(langs.contains(&"css"));
    assert!(langs.contains(&"javascript"));

    let folds = build_folds(src, &l);
    assert!(!folds.is_empty());
}

#[test]
fn lexes_query_execute_sql_injection_in_script_mode() {
    // A script `.cfc` like the one in the bug report: SQL is the first argument of
    // `queryExecute()`, written multi-line with `#...#` interpolation inside it.
    let src = r#"component src.model.em.SFQLLandingPage extends="model.em.SFQLLandingPage" {
    public any function getLeaveExpireSoonCard() {
        local.qry = queryExecute(
            sql: "
                select lt.leavename_#REQUEST.SCookie.LANG# as leavetype, egl.endvaliddate
                from ttadempgetleave egl
                inner join ttameavetype lt on lt.leave_code = egl.leave_code
                where 1 = 0 -- supaya tidak muncul di dashboard
                and egl.emp_id = :emp_id
                order by egl.endvaliddate
            ",
            params: { emp_id: {value: request.scookie.empid, sqltype: "cf_sql_varchar"} },
            options: { datasource: request.sdsn }
        );
        return { result: local.qry };
    }
}
"#;
    let l = lex(src, false);
    assert!(l.is_script_file, "component body must lex as CFScript");

    let inj = build_injections(src, &l);
    let sql: Vec<_> = inj.iter().filter(|i| i.language == "sql").collect();
    assert_eq!(sql.len(), 1, "expected exactly one sql injection, got {inj:?}");
    let body = &src[sql[0].start..sql[0].end];
    assert!(body.contains("select lt.leavename_"), "body: {body}");
    assert!(body.contains("order by egl.endvaliddate"));
    assert!(body.contains("#REQUEST.SCookie.LANG#"));
    // The quotes stay outside the region, and no other string is treated as SQL.
    assert!(body.starts_with('\n'), "region starts inside the string: {body:?}");
    assert!(inj.iter().all(|i| i.language == "sql"));

    // `#...#` inside the SQL is still lexed as CFScript, not swallowed as plain text.
    let hash = src.find("#REQUEST").expect("interpolation");
    assert!(
        l.tokens
            .iter()
            .any(|t| t.start == hash && t.category == TokenCategory::StringSpecial),
        "opening # of the interpolation must be a token"
    );

    // The `sqltype:` strings in `params` are ordinary strings, never SQL.
    let varchar = src.find("\"cf_sql_varchar\"").expect("sqltype value");
    assert!(l.is_in_string(varchar + 1));
    assert!(
        !inj
            .iter()
            .any(|i| varchar >= i.start && varchar < i.end),
        "sqltype value must not be injected as sql"
    );
}

#[test]
fn lexes_query_execute_positional_sql_and_ignores_plain_strings() {
    let src = r#"component {
    q = queryExecute("SELECT id, name FROM users WHERE active = 1", {id: 1}, {datasource: "app"});
    msg = "not sql at all";
    other = helper(sql: "select 1");
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    assert_eq!(inj.len(), 1, "only the queryExecute argument is sql: {inj:?}");
    assert_eq!(inj[0].language, "sql");
    assert_eq!(&src[inj[0].start..inj[0].end], "SELECT id, name FROM users WHERE active = 1");

    // A `sql:` argument of an unrelated call is not a query, and a plain string is not SQL.
    assert!(inj.iter().all(|i| i.language == "sql"));
    let plain = src.find("not sql at all").expect("plain string");
    assert!(!inj.iter().any(|i| plain >= i.start && plain < i.end));
}

/// The category of the first `word` at or after the `after` anchor, or `None` when the host
/// leaves that text to the injected language (which colours keywords, types and literals itself).
fn cat_after(l: &cfml_core::lexer::LexResult, src: &str, word: &str, after: &str) -> Option<TokenCategory> {
    let base = src
        .find(after)
        .unwrap_or_else(|| panic!("anchor {after:?} not found"));
    let at = src[base..]
        .find(word)
        .unwrap_or_else(|| panic!("{word:?} not found after {after:?}"))
        + base;
    let end = at + word.len();
    l.tokens
        .iter()
        .find(|t| t.start == at && t.end == end)
        .map(|t| t.category)
}

#[test]
fn sql_body_colours_identifiers_and_the_keywords_the_injection_colours() {
    // The query from the bug report, in script mode: identifiers must get a host token so the
    // colour scheme's `type` / `variable` colours reach them, and so must the reserved words
    // the injected language tags `Keyword` — same tag, so the same colour wherever the
    // injection reaches, and a lit `AND` instead of a plain one where it does not. Types,
    // numbers, comments and literals stay with the injected language.
    let src = r#"component {
    public any function getLeaveExpireSoonCard() {
        local.qry = queryExecute(
            sql: "
                select lt.leavename_#REQUEST.SCookie.LANG# as leavetype, egl.endvaliddate
                from ttadempgetleave egl
                inner join ttamleavetype lt on lt.leave_code = egl.leave_code
                where 1 = 0 -- supaya tidak muncul di dashboard
                and egl.emp_id = :emp_id
                order by egl.endvaliddate
            ",
            params: { emp_id: {value: request.scookie.empid} }
        );
        return local.qry;
    }
}
"#;
    let l = lex(src, false);
    let hl = build_highlights(&l);
    assert!(hl.windows(2).all(|w| w[0].range.end <= w[1].range.start));

    // Qualifiers, tables and the table's own alias.
    assert_eq!(cat_after(&l, src, "lt", "select "), Some(TokenCategory::Type));
    assert_eq!(
        cat_after(&l, src, "ttadempgetleave", "from "),
        Some(TokenCategory::Type)
    );
    assert_eq!(cat_after(&l, src, "egl", "ttadempgetleave "), Some(TokenCategory::Variable));
    assert_eq!(
        cat_after(&l, src, "ttamleavetype", "join "),
        Some(TokenCategory::Type)
    );
    assert_eq!(cat_after(&l, src, "lt", "ttamleavetype "), Some(TokenCategory::Variable));

    // Columns and the select-list alias.
    assert_eq!(cat_after(&l, src, "leavename_", "lt."), Some(TokenCategory::Variable));
    assert_eq!(cat_after(&l, src, "leavetype", "as "), Some(TokenCategory::Variable));
    assert_eq!(
        cat_after(&l, src, "leave_code", "on lt."),
        Some(TokenCategory::Variable)
    );
    assert_eq!(cat_after(&l, src, "egl", "and "), Some(TokenCategory::Type));
    assert_eq!(cat_after(&l, src, "emp_id", "and egl."), Some(TokenCategory::Variable));

    // A bind parameter is a column too, not bare text.
    assert_eq!(cat_after(&l, src, "emp_id", "= :"), Some(TokenCategory::Variable));

    // The injected language marks these `Keyword`; the host colours them with the same tag, so
    // the two never disagree — and a keyword in a string the injection never reaches is still
    // a keyword instead of plain text.
    for kw in ["select", "as", "from", "inner", "join", "on", "where", "and", "order", "by"] {
        let anchor = format!(" {kw} ");
        let at = src.find(&anchor).unwrap_or_else(|| panic!("{kw}")) + 1;
        assert_eq!(
            l.tokens
                .iter()
                .find(|t| t.start <= at && at < t.end)
                .map(|t| t.category),
            Some(TokenCategory::Keyword),
            "{kw} must be coloured as a keyword"
        );
    }
    assert!(cat_after(&l, src, "supaya", "0 -- ").is_none(), "comment is not a host token");

    // `#...#` inside the SQL is still CFScript.
    let hash = src.find("#REQUEST").expect("interpolation");
    assert!(
        l.tokens
            .iter()
            .any(|t| t.start == hash && t.category == TokenCategory::StringSpecial)
    );
}

#[test]
fn sql_body_colours_keyword_reserved_words_but_leaves_types_to_the_injection() {
    // `date` is reserved and the injected language tags it a type, so it stays with the
    // injection; `count` it tags `Keyword`, so the host colours it too. Right after a dot both
    // are plain columns and the host must colour them — that is the difference between a white
    // and a red `x.date`.
    let src = r#"component {
    q = queryExecute("select date, count from tt x where x.date = '2024-01-01' and x.count = 1");
}
"#;
    let l = lex(src, false);
    assert!(cat_after(&l, src, "date", "select ").is_none());
    assert_eq!(cat_after(&l, src, "count", "select "), Some(TokenCategory::Keyword));
    assert_eq!(cat_after(&l, src, "tt", "from "), Some(TokenCategory::Type));
    assert_eq!(cat_after(&l, src, "x", "tt "), Some(TokenCategory::Variable));
    assert_eq!(cat_after(&l, src, "x", "where "), Some(TokenCategory::Type));
    assert_eq!(cat_after(&l, src, "date", "where x."), Some(TokenCategory::Variable));
    assert_eq!(cat_after(&l, src, "count", "x."), Some(TokenCategory::Variable));
    assert!(cat_after(&l, src, "1", "count = ").is_none(), "numbers stay with the injection");
    assert!(cat_after(&l, src, "2024", "= '").is_none(), "string literal stays with the injection");
}

#[test]
fn cfquery_body_gets_identifier_tokens_too() {
    let src = r##"<cfquery name="qUsers" datasource="app">
    select lt.leave_code, egl.emp_id
    from ttadempgetleave egl
    inner join ttamleavetype lt on lt.leave_code = egl.leave_code
    where egl.emp_id = <cfqueryparam value="#url.id#" cfsqltype="cf_sql_varchar">
</cfquery>
"##;
    let l = lex(src, false);
    let hl = build_highlights(&l);
    assert!(hl.windows(2).all(|w| w[0].range.end <= w[1].range.start));

    assert_eq!(cat_after(&l, src, "lt", "select "), Some(TokenCategory::Type));
    assert_eq!(cat_after(&l, src, "leave_code", "select lt."), Some(TokenCategory::Variable));
    assert_eq!(cat_after(&l, src, "ttadempgetleave", "from "), Some(TokenCategory::Type));
    assert_eq!(cat_after(&l, src, "egl", "ttadempgetleave "), Some(TokenCategory::Variable));
    assert_eq!(
        cat_after(&l, src, "lt", "ttamleavetype "),
        Some(TokenCategory::Variable)
    );
    assert_eq!(
        cat_after(&l, src, "leave_code", "on lt."),
        Some(TokenCategory::Variable)
    );
    assert_eq!(cat_after(&l, src, "select", "<cfquery"), Some(TokenCategory::Keyword));
    assert_eq!(
        cat_after(&l, src, "inner", "from ttadempgetleave egl\n    "),
        Some(TokenCategory::Keyword)
    );

    // The inline <cfqueryparam> tag keeps its own tokens and is not swallowed as SQL text.
    let tag = src.find("<cfqueryparam").expect("tag");
    assert!(
        !l.tokens
            .iter()
            .any(|t| t.start <= tag && tag < t.end && t.category == TokenCategory::Variable)
    );
}

/// A query parked in a string variable (`LOCAL.txtQuery = "…"`) instead of being written
/// straight into `queryExecute(...)` or `<cfquery>`: the string is SQL all the same, so it
/// must become an `sql` region and its identifiers must be coloured by the host.
#[test]
fn sql_held_in_a_string_variable_is_injected_and_coloured() {
    let src = r#"component {
    public any function getShift() {
        LOCAL.txtQuery = "
            SELECT cntrd, TTAMSHIFTDAILY.daytype
            FROM TTAMSHIFTDAILY
            INNER JOIN TTARSHIFTGROUPDAILY ON TTAMSHIFTDAILY.shiftdailycode = TTARSHIFTGROUPDAILY.shiftdailycode
            WHERE TTARSHIFTGROUPDAILY.shiftgroupcode = :shiftgroupcode
            ORDER BY default_shift DESC, order_no ASC;
        ";
        LOCAL.q = queryExecute(LOCAL.txtQuery, { shiftgroupcode: {value: 1} });
    }
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    let sql: Vec<_> = inj.iter().filter(|i| i.language == "sql").collect();
    assert_eq!(sql.len(), 1, "the string variable must be one sql region: {inj:?}");
    let body = &src[sql[0].start..sql[0].end];
    assert!(body.starts_with('\n'), "region starts inside the quotes: {body:?}");
    assert!(!body.ends_with('"'), "region must stop at the closing quote: {body:?}");
    assert!(body.contains("ORDER BY default_shift DESC, order_no ASC;"), "body: {body}");

    // Tables, columns and bind parameters pick up the scheme's colours; keywords stay with
    // the injected language.
    assert_eq!(cat_after(&l, src, "cntrd", "SELECT "), Some(TokenCategory::Variable));
    assert_eq!(
        cat_after(&l, src, "TTAMSHIFTDAILY", "FROM "),
        Some(TokenCategory::Type)
    );
    assert_eq!(
        cat_after(&l, src, "shiftgroupcode", ":"),
        Some(TokenCategory::Variable)
    );
    assert_eq!(
        cat_after(&l, src, "SELECT", "txtQuery = \""),
        Some(TokenCategory::Keyword)
    );
    assert_eq!(
        cat_after(&l, src, "INNER", "daytype\n"),
        Some(TokenCategory::Keyword)
    );
    assert_eq!(
        cat_after(&l, src, "default_shift", "ORDER BY "),
        Some(TokenCategory::Variable)
    );
    assert_eq!(cat_after(&l, src, "order_no", ", "), Some(TokenCategory::Variable));

    // The call itself stays CFScript — it colours as a builtin rather than being swallowed
    // by the region above it.
    assert!(cat_after(&l, src, "queryExecute", "LOCAL.q = ").is_some());
}

/// The keywords of a query parked in a variable are coloured by the host with the very tag the
/// injected language gives them: `AND`, `IN`, `FROM`, `WHERE` and `ORDER BY` must not stay plain
/// text — which is what they did while the host left every reserved word to an injection that
/// the edit-path deadline can drop.
#[test]
fn keywords_of_a_query_in_a_string_variable_are_coloured() {
    let src = r#"component {
    textQuery = "TTAMSHIFTDAILY.daytype FROM TTAMSHIFTDAILY WHERE day_no IN (1, 2) AND company_id = :company_id ORDER BY day_no";
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    assert_eq!(
        inj.iter().filter(|i| i.language == "sql").count(),
        1,
        "the string is one sql region: {inj:?}"
    );
    for (kw, after) in [
        ("FROM", "daytype "),
        ("WHERE", "TTAMSHIFTDAILY "),
        ("IN", "day_no "),
        ("AND", ") "),
        ("ORDER", "company_id "),
    ] {
        assert_eq!(
            cat_after(&l, src, kw, after),
            Some(TokenCategory::Keyword),
            "{kw} must be coloured as a keyword"
        );
    }
    // A column is still a column, and the number stays with the injected language.
    assert_eq!(
        cat_after(&l, src, "day_no", "WHERE "),
        Some(TokenCategory::Variable)
    );
    assert!(cat_after(&l, src, "1", "IN (").is_none());
}

/// The interpolation inside a query held in a variable carries quotes —
/// `#cond eq "Y" ? "and a = 1" : ""#`. Those quotes belong to the CFScript expression, so the
/// string must run to its real closing quote instead of stopping at the first one.
#[test]
fn sql_string_variable_keeps_quotes_inside_hash_interpolation() {
    let src = r##"component {
    LOCAL.txtQuery = "
        SELECT cntrd
        FROM TTAMSHIFTDAILY
        WHERE shiftgroupcode = :shiftgroupcode
        #defaultshift eq "Y" ? "and default_shift = 'Y''" : ""#
        ORDER BY default_shift DESC;
    ";
    LOCAL.q = queryExecute(LOCAL.txtQuery, { shiftgroupcode: {value: 1} });
}
"##;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    let sql: Vec<_> = inj.iter().filter(|i| i.language == "sql").collect();
    assert_eq!(sql.len(), 1, "one region for the whole string: {inj:?}");
    let body = &src[sql[0].start..sql[0].end];
    assert!(
        body.contains("#defaultshift eq \"Y\" ? \"and default_shift = 'Y''\" : \"\"#"),
        "the interpolation stays inside the region: {body}"
    );
    assert!(body.contains("ORDER BY default_shift DESC;"), "body: {body}");

    // The `#` markers are tokens and the expression between them is CFScript, not SQL text.
    let open = src.find("#defaultshift").expect("opening #");
    assert!(
        l.tokens
            .iter()
            .any(|t| t.start == open && t.category == TokenCategory::StringSpecial)
    );
    // `eq` is the tell: CFScript lexes it as an operator, SQL would treat an unknown word as an
    // identifier, and the quotes around `Y` would end the region instead of staying a string.
    let eq = src.find(" eq ").expect("interpolation body") + 1;
    assert!(
        l.tokens
            .iter()
            .any(|t| t.start == eq && t.category == TokenCategory::Operator),
        "the interpolation must be lexed as CFScript, not as SQL text"
    );
}

/// Message strings of a real .cfc: a keyword in an English sentence plus a dotted name that
/// only lives inside a `#…#` interpolation is prose, not a query. The structure has to sit in
/// the SQL text itself for the body of a string to read as SQL.
#[test]
fn messages_whose_structure_sits_in_an_interpolation_are_not_sql() {
    let src = r#"component {
    a = "You have reached your '#getSettingWFH.policy_type#' quota this week by policy. Please stay in your work location and try again.";
    b = "Employee {#row.emp_id#} have no shift group on this day {#row.effective_date#}";
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    assert!(inj.is_empty(), "neither message is a query: {inj:?}");
    assert!(
        l.embedded_regions.is_empty(),
        "no SQL region: {:?}",
        l.embedded_regions
    );
    // …and no keyword of the sentence is coloured as one either (the string token that wraps
    // the whole message is not a keyword token).
    for word in ["and", "group", "on"] {
        let at = src.find(word).unwrap_or_else(|| panic!("{word}"));
        assert!(
            !l.tokens
                .iter()
                .any(|t| t.start == at && t.end == at + word.len()),
            "{word} of the message must stay plain text"
        );
    }
}

/// A plain string that merely mentions databases is not a query.
#[test]
fn a_plain_string_is_never_injected_as_sql() {
    let src = r#"component {
    a = "Create a new user record";
    b = "Please select a file from disk";
    c = "Delete this row";
    d = "Delete from cart";
    e = "Insert into the list below:
    1. first
    2. second";
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    assert!(
        inj.is_empty(),
        "no string here is a query, got {inj:?}: {src}"
    );
    assert!(
        l.embedded_regions.is_empty(),
        "no string here is an SQL region: {:?}",
        l.embedded_regions
    );
    // Every one of them is still an ordinary string spanning its own quotes.
    for needle in ["Create a new", "Delete from cart", "Insert into the list"] {
        let at = src.find(needle).expect(needle);
        let start = src[..at].rfind('"').expect("opening quote");
        let end = at + needle.len() + src[at + needle.len()..].find('"').expect("closing quote");
        assert!(
            l.string_ranges
                .iter()
                .any(|r| r.start == start && r.end == end + 1),
            "{needle} must stay an ordinary string, ranges: {:?}",
            l.string_ranges
        );
    }
}

/// SQL written in lower case, and a query parked in a variable on a single line with a bind
/// parameter, are queries all the same — the keyword case must not decide.
#[test]
fn sql_in_a_string_variable_is_detected_regardless_of_case() {
    let src = r#"component {
    q = "select id, name from users where active = 1";
    r = "select cntrd from TTAMSHIFTDAILY where shiftgroupcode = :shiftgroupcode";
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    let sql: Vec<_> = inj.iter().filter(|i| i.language == "sql").collect();
    assert_eq!(sql.len(), 2, "both strings are queries: {inj:?}");
    assert_eq!(cat_after(&l, src, "id", "select "), Some(TokenCategory::Variable));
    assert_eq!(
        cat_after(&l, src, "users", "from "),
        Some(TokenCategory::Type)
    );
}

/// A `#` that opens no expression is ordinary text, so the string ends at its real quote
/// instead of running on and swallowing the statements behind it.
#[test]
fn a_literal_hash_does_not_swallow_the_code_after_the_string() {
    let src = r##"component {
    a = "#";
    b = 1;
    c = "#not an expression";
    d = "price #5 and #10";
    e = "#5";
    f = 2;
    g = "#x#";
}
"##;
    let l = lex(src, false);
    // Every string ends where it should: `b = 1;` and `f = 2;` are code, not string text.
    let strings: Vec<_> = l
        .string_ranges
        .iter()
        .map(|r| &src[r.start..r.end])
        .collect();
    assert_eq!(
        strings,
        vec![
            "\"#\"",
            "\"#not an expression\"",
            "\"price #5 and #10\"",
            "\"#5\"",
            "\"#x#\"",
        ],
        "strings: {strings:?}"
    );
    for n in ["1", "2"] {
        assert!(
            l.tokens
                .iter()
                .any(|t| t.category == TokenCategory::Number && &src[t.start..t.end] == n),
            "`{n}` must be lexed as code: {:#?}",
            l.tokens
        );
    }
}

#[test]
fn parses_script_cfc_accessors_docblock_and_outline() {
    let src = r#"/**
 * User domain service.
 */
component accessors="true" extends="models.BaseService" {
    property name="userName" type="string" hint="Login handle";

    /**
     * Finds a user by id.
     * @param id Numeric user id
     * @return struct
     */
    public struct function findById(required numeric id) {
        var helper = new models.Helper();
        return helper.load(arguments.id);
    }
}
"#;
    let l = lex(src, false);
    assert!(l.is_script_file);
    let p = parse(src, &l);
    let comp = p.component.as_ref().expect("component");
    assert_eq!(comp.extends.as_deref(), Some("models.BaseService"));
    assert!(comp.accessors);
    assert_eq!(p.properties.len(), 1);
    // Explicit findById + implicit getUserName + setUserName
    assert!(p.find_function("findById").is_some());
    assert!(p.find_function("getUserName").is_some());
    assert!(p.find_function("setUserName").is_some());

    let outline = build_outline("/proj/models/UserService.cfc", &p, true);
    assert_eq!(outline[0].name, "UserService");
    assert!(outline.len() >= 5);
}

#[test]
fn parses_tag_cfc_and_detects_matching_and_unclosed_tags() {
    let src = r#"<cfcomponent output="false">
    <cffunction name="hello" access="public" returntype="string">
        <cfargument name="who" type="string" required="true">
        <cfreturn "hi " & arguments.who>
    </cffunction>
</cfcomponent>
"#;
    let l = lex(src, false);
    assert!(!l.is_script_file);
    let p = parse(src, &l);
    let f = p.find_function("hello").expect("hello fn");
    assert_eq!(f.params.len(), 1);
    assert_eq!(f.params[0].name, "who");

    let diags = diagnostics(src, &l, CfmlEngine::All);
    assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");

    let open_at = src.find("<cffunction").unwrap() + 2;
    let close_at = find_matching_tag(&l, open_at).expect("matching closing tag");
    assert!(src[close_at..].starts_with("cffunction>"));

    let bad = "<cfif true>\n<cfoutput>hi\n</cfif>";
    let bad_lex = lex(bad, false);
    let bad_diags = diagnostics(bad, &bad_lex, CfmlEngine::All);
    assert!(bad_diags.iter().any(|d| d.code == "cfml-unclosed-tag"));
}

#[test]
fn hover_signature_help_inlay_hints_and_completion_work() {
    let helper_src = r#"component {
    public struct function load(required numeric id, boolean includeMeta = false) {
        return {};
    }
}
"#;
    let main_src = r#"component {
    public void function run() {
        var helper = new models.Helper();
        helper.load(42, true);
        arrayAppend([], 1);
        var x = cgi.REMOTE_ADDR;
    }
}
"#;
    let helper_cfc = build_workspace_cfc(
        "/proj",
        "/proj/models/Helper.cfc",
        "models/Helper.cfc",
        helper_src,
        "",
    )
    .unwrap();
    let cfcs = vec![helper_cfc];

    let l = lex(main_src, false);
    let p = parse(main_src, &l);
    let lines = LineIndex::new(main_src);

    // Hover on `arrayAppend`
    let app_pos = lines.pos_at(main_src, main_src.find("arrayAppend").unwrap() + 2);
    let h = hover(main_src, &l, &p, app_pos, CfmlEngine::All, &cfcs).expect("hover");
    assert!(h.markdown.contains("arrayAppend"));

    // Hover on `cgi.REMOTE_ADDR`
    let cgi_pos = lines.pos_at(main_src, main_src.find("REMOTE_ADDR").unwrap() + 2);
    let h_cgi = hover(main_src, &l, &p, cgi_pos, CfmlEngine::All, &cfcs).expect("cgi hover");
    assert!(h_cgi.markdown.contains("CGI.REMOTE_ADDR"));

    // Hover on `helper.load`
    let load_pos = lines.pos_at(main_src, main_src.find("load(").unwrap() + 1);
    let h_load = hover(main_src, &l, &p, load_pos, CfmlEngine::All, &cfcs).expect("cfc method hover");
    assert!(h_load.markdown.contains("models.Helper"));

    // Signature help inside `helper.load(42, |true)`
    let sig_pos = lines.pos_at(main_src, main_src.find("true)").unwrap());
    let sig = signature_help(main_src, &p, sig_pos, CfmlEngine::All, &cfcs).expect("sig help");
    assert_eq!(sig.active_parameter, 1);
    assert!(sig.signatures[0].label.contains("load("));

    // Inlay hints for `helper.load(42, true)`
    let full_span = TextSpan::new(TextPos::new(0, 0), TextPos::new(20, 0));
    let hints = inlay_hints(
        main_src,
        &l,
        &p,
        full_span,
        true,
        Some("Main"),
        &cfcs,
    );
    assert!(hints.iter().any(|h| h.label == "Main"));
    assert!(hints.iter().any(|h| h.label == "id:"));
    assert!(hints.iter().any(|h| h.label == "includeMeta:"));

    // Go to definition on `helper.load`
    let defs = find_definition("/proj/Main.cfc", main_src, &p, load_pos, &cfcs, |_| None);
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].path, "/proj/models/Helper.cfc");

    // Completion after `cgi.`
    let dot_src = "component { function f() { cgi.";
    let dot_lex = lex(dot_src, false);
    let dot_parsed = parse(dot_src, &dot_lex);
    let items = complete(
        dot_src,
        &dot_lex,
        &dot_parsed,
        TextPos::new(0, dot_src.len() as u32),
        &CompletionOptions::default(),
        &cfcs,
        &[],
    );
    assert!(items.iter().any(|i| i.label == "REQUEST_METHOD"));
}

#[test]
fn package_path_and_comment_toggle_work() {
    assert_eq!(
        path_to_cfc_package("/proj", "/proj/www/models/User.cfc", "www").as_deref(),
        Some("models.User")
    );

    let tag_src = "<cfoutput>hello</cfoutput>";
    let tag_lex = lex(tag_src, false);
    let (_, rep) = toggle_comment_edit(tag_src, &tag_lex, 0, 0).unwrap();
    assert_eq!(rep, "<!--- <cfoutput>hello</cfoutput> --->");

    let script_src = "var x = 1;";
    let script_lex = lex(script_src, true);
    let (_, rep2) = toggle_comment_edit(script_src, &script_lex, 0, 0).unwrap();
    assert_eq!(rep2, "// var x = 1;");
}

#[test]
fn inheritance_chain_cycle_guard_and_chained_return_types() {
    let grand_src = "component {\n  public string function grandMethod(required numeric code) {\n    return \"ok\";\n  }\n}\n";
    let parent_src = "component extends=\"models.Grand\" {\n  property models.User userModel;\n  public models.User function getUser(required numeric id) {\n    return new models.User();\n  }\n}\n";
    let child_src = "component extends=\"models.Parent\" {\n  public string function runChild() {\n    return super.grandMethod(7);\n  }\n}\n";
    let user_src = "component {\n  public string function getDisplayName() {\n    return \"Ada\";\n  }\n}\n";
    let cycle_a = "component extends=\"models.CycleB\" {}\n";
    let cycle_b = "component extends=\"models.CycleA\" {}\n";

    let cfcs = vec![
        build_workspace_cfc("/proj", "/proj/models/Grand.cfc", "models/Grand.cfc", grand_src, "").unwrap(),
        build_workspace_cfc("/proj", "/proj/models/Parent.cfc", "models/Parent.cfc", parent_src, "").unwrap(),
        build_workspace_cfc("/proj", "/proj/models/Child.cfc", "models/Child.cfc", child_src, "").unwrap(),
        build_workspace_cfc("/proj", "/proj/models/User.cfc", "models/User.cfc", user_src, "").unwrap(),
        build_workspace_cfc("/proj", "/proj/models/CycleA.cfc", "models/CycleA.cfc", cycle_a, "").unwrap(),
        build_workspace_cfc("/proj", "/proj/models/CycleB.cfc", "models/CycleB.cfc", cycle_b, "").unwrap(),
    ];

    // Shorthand dotted property type: `property models.User userModel;`
    let parent_cfc = cfcs.iter().find(|c| c.dotted_path == "models.Parent").unwrap();
    assert_eq!(parent_cfc.parsed.properties[0].prop_type, "models.User");

    // Child `super.grandMethod` resolves across Parent -> Grand with exact line/col span
    let child_lex = lex(child_src, false);
    let child_parsed = parse(child_src, &child_lex);
    let child_lines = LineIndex::new(child_src);
    let gm_pos = child_lines.pos_at(child_src, child_src.find("grandMethod").unwrap() + 2);
    let defs = find_definition("/proj/models/Child.cfc", child_src, &child_parsed, gm_pos, &cfcs, |_| None);
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].path, "/proj/models/Grand.cfc");
    assert_eq!(defs[0].span.start.line, 1);

    let h = hover(child_src, &child_lex, &child_parsed, gm_pos, CfmlEngine::All, &cfcs).unwrap();
    assert!(h.markdown.contains("models.Grand"));

    // Cycle-guarded completion on `CycleA`
    let cyc_src = "component { function test() { var a = new models.CycleA(); a.";
    let cyc_lex = lex(cyc_src, false);
    let cyc_parsed = parse(cyc_src, &cyc_lex);
    let _ = complete(
        cyc_src,
        &cyc_lex,
        &cyc_parsed,
        TextPos::new(0, cyc_src.len() as u32),
        &CompletionOptions::default(),
        &cfcs,
        &[],
    );

    // Chained return type inference: `var u = svc.getUser(1); u.getDisplayName()`
    let caller_src = "component {\n  public void function demo() {\n    var svc = new models.Child();\n    var u = svc.getUser(1);\n    u.getDisplayName();\n    svc.grandMethod(9);\n  }\n}\n";
    let caller_lex = lex(caller_src, false);
    let caller_parsed = parse(caller_src, &caller_lex);
    let caller_lines = LineIndex::new(caller_src);
    let disp_pos = caller_lines.pos_at(caller_src, caller_src.find("getDisplayName").unwrap() + 2);
    let disp_defs = find_definition("/proj/Caller.cfc", caller_src, &caller_parsed, disp_pos, &cfcs, |_| None);
    assert_eq!(disp_defs.len(), 1);
    assert_eq!(disp_defs[0].path, "/proj/models/User.cfc");
    assert_eq!(disp_defs[0].span.start.line, 1);

    let grand_call_pos = caller_lines.pos_at(caller_src, caller_src.find("grandMethod").unwrap() + 2);
    let grand_sig = signature_help(caller_src, &caller_parsed, caller_lines.pos_at(caller_src, caller_src.find("9)").unwrap()), CfmlEngine::All, &cfcs).unwrap();
    assert!(grand_sig.signatures[0].label.contains("grandMethod("));
    let _ = grand_call_pos;

    let hints = inlay_hints(
        caller_src,
        &caller_lex,
        &caller_parsed,
        TextSpan::new(TextPos::new(0, 0), TextPos::new(10, 0)),
        true,
        None,
        &cfcs,
    );
    assert!(hints.iter().any(|x| x.label == "code:"));
}

#[test]
fn expression_tags_cfobject_cfinvoke_and_docblock_work() {
    let svc_src = "component {\n  public string function ping(required string host) {\n    return arguments.host;\n  }\n}\n";
    let cfcs = vec![
        build_workspace_cfc("/proj", "/proj/models/Svc.cfc", "models/Svc.cfc", svc_src, "").unwrap(),
    ];

    // Completion inside `<cfset svc.` must suggest `ping`
    let cfset_src = "<cfset svc = new models.Svc()>\n<cfset svc.";
    let cfset_lex = lex(cfset_src, false);
    let cfset_parsed = parse(cfset_src, &cfset_lex);
    let items = complete(
        cfset_src,
        &cfset_lex,
        &cfset_parsed,
        TextPos::new(1, "<cfset svc.".len() as u32),
        &CompletionOptions::default(),
        &cfcs,
        &[],
    );
    assert!(items.iter().any(|i| i.label == "ping"));

    // `<cfobject>` and `<cfinvoke>` references and definition
    let tag_src = "<cfobject component=\"models.Svc\" name=\"obj\">\n<cfset obj.ping(\"a\")>\n<cfinvoke component=\"models.Svc\" method=\"ping\">\n";
    let tag_lex = lex(tag_src, false);
    let tag_parsed = parse(tag_src, &tag_lex);
    let links = document_links(tag_src, &tag_parsed, &cfcs, |_| None);
    assert_eq!(links.len(), 2);

    let lines = LineIndex::new(tag_src);
    let ping_pos = lines.pos_at(tag_src, tag_src.find("ping(").unwrap() + 1);
    let defs = find_definition("/proj/test.cfm", tag_src, &tag_parsed, ping_pos, &cfcs, |_| None);
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].path, "/proj/models/Svc.cfc");
    assert_eq!(defs[0].span.start.line, 1);

    // DocBlock generator
    let svc_lex = lex(svc_src, false);
    let svc_parsed = parse(svc_src, &svc_lex);
    let (title, _, block) = build_docblock_for_line(svc_src, &svc_lex, &svc_parsed, 1).unwrap();
    assert!(title.contains("ping"));
    assert!(block.contains("@param host string"));
    assert!(block.contains("@return string"));

    let stats = compute_code_map_stats(&cfcs, &["models/Svc.cfc".into(), "index.cfm".into()]);
    assert_eq!(stats.components, 1);
    assert_eq!(stats.templates, 1);
    assert_eq!(stats.explicit_functions, 1);
}

/// A query is usually assembled one piece at a time — `LOCAL.sqlq &= "AND company_id = :id"` —
/// so a fragment keyword *plus* an SQL signal is enough to colour it, the same test the
/// Neovim config this plugin replaces applies.
#[test]
fn sql_fragments_parked_in_string_variables_are_injected() {
    let src = r#"component {
    a = "AND mtdh.Paydate = :paydate";
    b = "WHERE EC.company_id = :company_id";
    c = "ORDER BY default_shift DESC";
    d = "GROUP BY company_id";
    e = "INNER JOIN TTARSHIFTGROUPDAILY ON TTAMSHIFTDAILY.code = TTARSHIFTGROUPDAILY.code";
    f = "SELECT cntrd, TTAMSHIFTDAILY.daytype";
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    let sql: Vec<_> = inj.iter().filter(|i| i.language == "sql").collect();
    assert_eq!(sql.len(), 6, "every fragment is a query: {inj:?}");
    // The fragments get their identifiers coloured too, not just their keywords.
    assert_eq!(
        cat_after(&l, src, "Paydate", "mtdh."),
        Some(TokenCategory::Variable)
    );
}

/// The signal is what keeps English out: a string that merely starts with `and`, `where` or
/// `select` stays an ordinary string, and so does a bare keyword.
#[test]
fn prose_that_starts_with_a_fragment_word_is_not_sql() {
    let src = r#"component {
    a = "and then we ship it";
    b = "on the left";
    c = "where is it";
    d = "order";
    e = "SELECT";
    f = "Insert into the list below:
    1. first";
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    assert!(
        inj.is_empty(),
        "none of these is a query, got {inj:?}: {src}"
    );
    assert!(
        l.embedded_regions.is_empty(),
        "no SQL region: {:?}",
        l.embedded_regions
    );
}

/// A query assembled over several statements — the column list of one `&`-concatenated piece
/// and the `FROM`/`WHERE`/`ORDER BY` body of the next — is query text in both pieces, even
/// though neither opens with a keyword. This is the shape of `textQuery` in a real .cfc.
#[test]
fn a_query_assembled_across_pieces_is_injected() {
    let src = r#"component {
    textQuery = textQuery&"TTAMSHIFTDAILY.daytype daytype, TTAMSHIFTDAILY.overtimecode, ";
    textQuery = textQuery&" TTAMSHIFTDAILY.daytype daytype,
        FROM TTAMSHIFTDAILY, TTARSHIFTGROUPDAILY
        WHERE TTAMSHIFTDAILY.shiftdailycode = TTARSHIFTGROUPDAILY.shiftdailycode
        and TTARSHIFTGROUPDAILY.shiftgroupcode = :shiftgroupcode
        ORDER BY default_shift DESC, order_no ASC";
    textQuery &= "TTARSHIFTGROUPDAILY.company_id = :company_id";
    LOCAL.q = queryExecute(textQuery, { shiftgroupcode: {value: 1} });
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    let sql: Vec<_> = inj.iter().filter(|i| i.language == "sql").collect();
    assert_eq!(sql.len(), 3, "every piece is query text: {inj:?}");

    // The regions stop at their own closing quote and start inside it.
    let first = &src[sql[0].start..sql[0].end];
    assert_eq!(first, "TTAMSHIFTDAILY.daytype daytype, TTAMSHIFTDAILY.overtimecode, ");

    // Identifiers pick up the scheme's colours; the keywords stay with the injected language.
    assert_eq!(
        cat_after(&l, src, "daytype", "TTAMSHIFTDAILY."),
        Some(TokenCategory::Variable)
    );
    assert_eq!(
        cat_after(&l, src, "shiftgroupcode", ":"),
        Some(TokenCategory::Variable)
    );
    assert_eq!(
        cat_after(&l, src, "WHERE", "FROM TTAMSHIFTDAILY"),
        Some(TokenCategory::Keyword),
        "WHERE is coloured the way the injected sql colours it"
    );
    assert_eq!(
        cat_after(&l, src, "ORDER", "shiftgroupcode\n"),
        Some(TokenCategory::Keyword),
        "ORDER is coloured the way the injected sql colours it"
    );
    // The call itself stays CFScript.
    assert!(cat_after(&l, src, "queryExecute", "LOCAL.q = ").is_some());
}

/// The wider net must not catch prose, markup or a query string built for a URL — all of them
/// carry a keyword, an equals sign or a comma somewhere.
#[test]
fn prose_markup_and_query_strings_stay_plain_strings() {
    let src = r#"component {
    a = "Please select a file from disk";
    b = "The order = 5";
    c = "<p>set on</p>";
    d = "See " & "docs.cfm";
    e = "Hello, " & "world";
    f = "<td align='left'>" & "</td>";
    g = "index.cfm?sort=" & "name&order=asc";
    h = "and then we ship it";
}
"#;
    let l = lex(src, false);
    let inj = build_injections(src, &l);
    assert!(inj.is_empty(), "none of these is a query: {inj:?}");
    assert!(
        l.embedded_regions.is_empty(),
        "no SQL region: {:?}",
        l.embedded_regions
    );
}

#[test]
fn cfif_inside_cfquery_body_is_closed_by_its_inline_end_tag() {
    // `<cfif>` … `</cfif>` written inline in the SQL body of a `<cfquery>`: the closing tag is
    // CFML markup too and must be lexed, otherwise the whole `<cfif>` looks unclosed.
    let src = r##"<cfquery name="qData" datasource="#iif(isDefined("DSN"), "DSN", "ATTRIBUTES.DSN")#">
    select THRMreimInterface.emp_id
    from THRMEmpPersonData pdata
    where period_code = <cfif qLocation.worklocation_code EQ 'G08UP'> 'MONTHLYG8' <cfelse> 'MONTHLY' </cfif>
      and company_id = 108
      and month(PayStartDate) = #month(EndDate)#
    group by THRMreimInterface.emp_id
</cfquery>
"##;
    let l = lex(src, false);
    let diags = diagnostics(src, &l, CfmlEngine::All);
    assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");

    let cfif_at = src.find("<cfif").unwrap() + 2;
    let close_at = find_matching_tag(&l, cfif_at).expect("matching </cfif>");
    assert!(src[close_at..].starts_with("cfif>"));
}



#[test]
fn custom_tags_are_not_reported_as_unclosed() {
    // A `cf…` name that is not a documented CFML tag is a custom tag; it may be invoked
    // without an end tag, so neither the open nor the close form is a problem.
    let cases = [
        // The shape used by DO_SF_V32_HRMSALARYCOMPONENT.cfm — attributes, no end tag.
        "<CF_DO_SF_V32_HRMSALARYCOMPONENT\n    EMPID = \"#Attributes.empid#\"\n    PERIODE = \"#periodrecur#\"\n>",
        "<CF_DO_SF_V32_HRMDECRYPT ATTRIBUTES=\"x\">",
        "<cf_mytag attr=\"1\">",
        "<cf_mytag>x</cf_mytag>",
        "<cfmodule name=\"myTag.cfm\">",
        "<cfmodule template=\"inc/header.cfm\" attributecollection=\"x\">",
        // `cfhttp` is non-closing, so it is used bare (an end tag would itself be invalid).
        "<cfhttp url=\"https://example.com\">",
    ];
    for src in cases {
        let l = lex(src, false);
        let d = diagnostics(src, &l, CfmlEngine::All);
        assert!(d.is_empty(), "unexpected diagnostics for {src:?}: {d:?}");
    }
}

#[test]
fn a_custom_tag_does_not_hide_a_real_unclosed_tag() {
    // The custom tag is matched silently, but a documented tag left open is still an error.
    let src = "<CF_DO_SF_V32_HRMSALARYCOMPONENT EMPID=\"1\">\n<cfoutput>hi\n";
    let l = lex(src, false);
    let d = diagnostics(src, &l, CfmlEngine::All);
    assert_eq!(d.len(), 1, "diagnostics: {d:?}");
    assert_eq!(d[0].code, "cfml-unclosed-tag");
    assert!(d[0].message.contains("cfoutput"), "message: {}", d[0].message);

    // …and an unknown closing tag on its own is not "unexpected" either.
    let lone_close = "</CF_DO_SF_V32_HRMDECRYPT>";
    let l2 = lex(lone_close, false);
    assert!(diagnostics(lone_close, &l2, CfmlEngine::All).is_empty());
}

#[test]
fn custom_tag_patterns_are_case_insensitive_globs() {
    // The names actually seen in the project.
    assert!(glob_match("cf_*", "cf_mytag"));
    assert!(glob_match("cf_*", "CF_DO_SF_V32_HRMSALARYCOMPONENT"));
    assert!(glob_match("cf_*", "CF_DO_SF_V32_HRMDECRYPT"));
    // …and the real CFML tags that must NOT be swallowed by the same pattern.
    assert!(!glob_match("cf_*", "cfif"));
    assert!(!glob_match("cf_*", "cfoutput"));
    assert!(!glob_match("cf_*", "cfquerry"));

    assert!(glob_match("myco:*", "myco:header"));
    assert!(glob_match("*tag", "customtag"));
    assert!(glob_match("cf?*", "cfx"));
    assert!(glob_match("", ""));
    assert!(!glob_match("", "cfif"));

    assert_eq!(
        parse_tag_patterns(" cf_*, myco_* ;\n ns_ "),
        vec!["cf_*", "myco_*", "ns_"]
    );
    assert!(parse_tag_patterns("  ,  ").is_empty());
}

#[test]
fn unknown_cf_tags_are_reported_only_when_the_setting_is_on() {
    let strict = DiagnosticOptions {
        report_unknown_cf_tags: true,
        ..DiagnosticOptions::default()
    };

    // Off by default: a typo and a custom tag are both silent (no false positives).
    let typo = "<cfquerry>select 1</cfquerry>";
    let l = lex(typo, false);
    assert!(diagnostics(typo, &l, CfmlEngine::All).is_empty());

    // On: the undocumented name is flagged — as a warning, and once per tag.
    let d = diagnostics_with_options(typo, &l, CfmlEngine::All, &strict);
    assert_eq!(d.len(), 2, "diagnostics: {d:?}");
    assert!(d.iter().all(|e| e.code == "cfml-unknown-tag" && !e.is_error), "{d:?}");

    // The default pattern keeps custom tags out of strict mode entirely.
    let custom = "<cf_mytag>x</cf_mytag>";
    let l2 = lex(custom, false);
    assert!(diagnostics_with_options(custom, &l2, CfmlEngine::All, &strict).is_empty());

    // Documented tags keep their unclosed check even under strict mode.
    let mixed = "<cfoutput>hi";
    let l3 = lex(mixed, false);
    let d3 = diagnostics_with_options(mixed, &l3, CfmlEngine::All, &strict);
    assert_eq!(d3.len(), 1, "diagnostics: {d3:?}");
    assert_eq!(d3[0].code, "cfml-unclosed-tag");
}

#[test]
fn a_custom_tag_pattern_can_exempt_a_documented_tag() {
    // `cfoutput` is documented, but a project may declare its own namesake a custom tag.
    let src = "<cfoutput>hi";
    let l = lex(src, false);
    assert_eq!(diagnostics(src, &l, CfmlEngine::All).len(), 1);

    let opts = DiagnosticOptions {
        custom_tag_patterns: parse_tag_patterns("cfoutput"),
        report_unknown_cf_tags: false,
    };
    assert!(diagnostics_with_options(src, &l, CfmlEngine::All, &opts).is_empty());
}

/// Crude delimiter tally — the sources below keep brackets out of their strings and comments.
fn assert_delimiters_balance(segment: &str) {
    let (mut paren, mut bracket, mut brace) = (0i64, 0i64, 0i64);
    for c in segment.chars() {
        match c {
            '(' => paren += 1,
            ')' => paren -= 1,
            '[' => bracket += 1,
            ']' => bracket -= 1,
            '{' => brace += 1,
            '}' => brace -= 1,
            _ => {}
        }
        assert!(
            paren >= 0 && bracket >= 0 && brace >= 0,
            "a delimiter closed before anything opened it: {segment:?}"
        );
    }
    assert_eq!(
        (paren, bracket, brace),
        (0, 0, 0),
        "a delimiter left open: {segment:?}"
    );
}

#[test]
fn javascript_injections_are_only_emitted_as_complete_units() {
    // The host mints a masked `.openidea-injected-<n>.js` document per range and parses it on its
    // own: a raw `<cfset …>` comes back as a JSX parse error, and a range cut through an open
    // brace comes back as an unexpected end of input.
    let inside = "<script>\nfunction a() {\n<cfset x=1>\n  b();\n}\n</script>\n";
    let l = lex(inside, false);
    let js: Vec<_> = build_injections(inside, &l)
        .into_iter()
        .filter(|i| i.language == "javascript")
        .collect();
    // `{` and `}` straddle the dropped line, so only the balanced remainder qualifies.
    assert_eq!(js.len(), 1, "injections: {js:?}");
    let kept = &inside[js[0].start..js[0].end];
    assert!(kept.contains("b();"), "{kept:?}");
    assert!(!kept.contains("function a()"), "{kept:?}");
    assert_delimiters_balance(kept);

    // A CFML tag between two whole functions costs nothing — both sides stay parseable.
    let between = "<script>\nfunction a() { x(); }\n<cfset y=1>\nfunction b() { z(); }\n</script>\n";
    let l2 = lex(between, false);
    let js2: Vec<_> = build_injections(between, &l2)
        .into_iter()
        .filter(|i| i.language == "javascript")
        .collect();
    assert_eq!(js2.len(), 2, "injections: {js2:?}");
    assert!(between[js2[0].start..js2[0].end].contains("function a()"), "{js2:?}");
    assert!(between[js2[1].start..js2[1].end].contains("function b()"), "{js2:?}");

    // A block without a single CFML tag is passed through untouched, and SQL is never split.
    let plain = "<script>\nvar x = 1;\n</script>\n<cfquery>select 1</cfquery>\n";
    let l3 = lex(plain, false);
    let plain_inj = build_injections(plain, &l3);
    assert_eq!(plain_inj.len(), 2, "injections: {plain_inj:?}");
    assert_eq!(plain_inj[0].language, "javascript");
    assert_eq!(plain_inj[1].language, "sql");

    // A CFML tag on the very first/last line trims rather than producing empty ranges.
    let edge = "<script>\n<cfset a=1>\nvar x = 1;\n<cfset b=2>\n</script>\n";
    let l4 = lex(edge, false);
    let edge_inj = build_injections(edge, &l4);
    assert_eq!(edge_inj.len(), 1, "injections: {edge_inj:?}");
    assert!(edge[edge_inj[0].start..edge_inj[0].end].contains("var x = 1;"));
}

#[test]
fn a_script_body_cut_by_cfml_only_yields_complete_javascript_pieces() {
    // The layout of BahanFromSF5/aktuaria/index.cfm, CRLF line endings and all: the `<cfset …>`
    // lines sit *inside* two of the three function bodies, so neither of those functions can
    // become a document of its own, while the CFML-free one and both one-line calls can. The
    // real file's segments were additionally checked with `node --check`.
    let src = r#"    <script>
		function doShow(sender)
		{
			if (sender.value == 5 || sender.value == 6)
			{
				document.getElementById("idAward").style.display = "";
			} else document.getElementById("idAward").style.display = "none";
		}

		function doProcess(sender)
		{
			var blUserConfimation = confirm("Proses data?");
			if (blUserConfimation == true)
			{
				<cfset vartemplate="popup.cfm">
				<cfset varquerystring="?FID=HR9988&menu=1">
				JavaScript:ON_Submit('#Application.stApp.Web_Path[VST_IDX]#/#varTemplate#&task=print','Print')
			}
		}

		function doPreview(sender, option)
		{
			<cfset vartemplate="popup.cfm">
			<cfset varquerystring="?FID=HR9988&menu=1">
			JavaScript:ON_Submit('#Application.stApp.Web_Path[VST_IDX]#/#varTemplate#&type='+option,'Print')
		}
	</script>
"#
    .replace('\n', "\r\n");

    let l = lex(&src, false);
    let js: Vec<_> = build_injections(&src, &l)
        .into_iter()
        .filter(|i| i.language == "javascript")
        .collect();
    assert_eq!(js.len(), 3, "injections: {js:?}");
    for seg in &js {
        let text = &src[seg.start..seg.end];
        assert!(!text.to_ascii_lowercase().contains("<cf"), "CFML leaked: {text:?}");
        assert!(!text.contains("</script>"), "markup leaked: {text:?}");
        assert_delimiters_balance(text);
    }
    // The CFML-free function survives whole; the two cut in half do not.
    assert!(src[js[0].start..js[0].end].contains("function doShow"), "{js:?}");
    assert!(!src[js[0].start..js[0].end].contains("doProcess"), "{js:?}");
    assert!(src[js[1].start..js[1].end].contains("task=print"), "{js:?}");
    assert!(src[js[2].start..js[2].end].contains("+option"), "{js:?}");
}

/// Runs against a file only present on the machine the plugin is developed on.
#[test]
#[ignore = "reads a local fixture outside the repository"]
fn local_index_cfm_is_structurally_clean() {
    let path = "/Users/asepkomarudin/Office/dataon_code/sf7/Danone/BahanFromSF5/aktuaria/index.cfm";
    let src = std::fs::read_to_string(path).expect("fixture");
    let l = lex(&src, false);

    let opts = DiagnosticOptions::default();
    let offenders: Vec<_> = diagnostics_with_options(&src, &l, CfmlEngine::All, &opts)
        .into_iter()
        .filter(|d| matches!(d.code, "cfml-unclosed-tag" | "cfml-unexpected-close-tag"))
        .collect();
    assert!(offenders.is_empty(), "{offenders:?}");

    let js: Vec<_> = build_injections(&src, &l)
        .into_iter()
        .filter(|i| i.language == "javascript")
        .collect();
    assert_eq!(js.len(), 3, "injections: {js:?}");
    for seg in &js {
        let text = &src[seg.start..seg.end];
        assert!(!text.to_ascii_lowercase().contains("<cf"), "CFML leaked: {text:?}");
        assert!(!text.contains("</script>"), "markup leaked: {text:?}");
        assert_delimiters_balance(text);
    }
}

#[test]
fn a_cfif_written_inside_an_attribute_list_still_finds_its_end_tag() {
    // BahanFromSF5/aktuaria/index.cfm:109 — `<cfif>` sits inside `<option>`'s attribute list,
    // which is how `selected` is made conditional. It used to be swallowed as an attribute name
    // of `<option>`, so `</cfif>` was reported as having nothing to close.
    let src = concat!(
        "<select>\n",
        "<cfloop from=\"1\" to=\"12\" index=\"i\">\n",
        "<option value=\"#i#\" <cfif month(now()) eq i>selected</cfif>>#i#</option>\n",
        "</cfloop>\n",
        "</select>\n",
    );
    let l = lex(src, false);

    // Source order survives even though `<option>` only finishes reading after its nested tags.
    let order: Vec<&str> = l.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        order,
        ["select", "cfloop", "option", "cfif", "cfif", "option", "cfloop", "select"],
        "tags: {order:?}"
    );

    let opts = DiagnosticOptions::default();
    let offenders: Vec<_> = diagnostics_with_options(src, &l, CfmlEngine::All, &opts)
        .into_iter()
        .filter(|d| matches!(d.code, "cfml-unclosed-tag" | "cfml-unexpected-close-tag"))
        .collect();
    assert!(offenders.is_empty(), "{offenders:?}");

    // A genuinely stray `</cfif>` is still reported — the fix is not a blanket suppression.
    let stray = "<cfloop></cfif></cfloop>";
    let l2 = lex(stray, false);
    let still: Vec<_> = diagnostics_with_options(stray, &l2, CfmlEngine::All, &opts)
        .into_iter()
        .filter(|d| d.code == "cfml-unexpected-close-tag")
        .collect();
    assert_eq!(still.len(), 1, "{still:?}");
}

#[test]
fn optional_end_tags_are_matched_when_written_and_forgiven_when_omitted() {
    // cfhttp / cfprocessingdirective sit in neither camp: their end tag is optional, so both
    // `<cfhttp …></cfhttp>` and a bare `<cfhttp …>` are legal. They used to be listed as
    // non-closing, which made the *written* end tag report as unexpected.
    let opts = DiagnosticOptions::default();
    let codes = |src: &str| -> Vec<&'static str> {
        let l = lex(src, false);
        diagnostics_with_options(src, &l, CfmlEngine::All, &opts)
            .iter()
            .map(|d| d.code)
            .collect()
    };

    // Written end tag finds its opener.
    assert_eq!(
        codes("<cfhttp url=\"x\"><cfhttpparam name=\"a\" value=\"b\"></cfhttp>"),
        [] as [&str; 0]
    );
    // Omitted end tag is forgiven.
    assert_eq!(
        codes("<cfhttp url=\"x\" />"),
        [] as [&str; 0],
    );
    assert_eq!(codes("<cfprocessingdirective suppresswhitespace=\"yes\">"), [] as [&str; 0]);
    assert_eq!(
        codes("<cfprocessingdirective suppresswhitespace=\"yes\">a</cfprocessingdirective>"),
        [] as [&str; 0]
    );

    // An end tag with no opener is still an error — the fix is not a blanket suppression.
    assert_eq!(codes("</cfhttp>"), ["cfml-unexpected-close-tag"]);
    assert_eq!(
        codes("<cfprocessingdirective>x</cfprocessingdirective>"),
        [] as [&str; 0]
    );

    // An optional tag popped by an outer end tag is not reported either, while the outer
    // container that genuinely has no end tag still is.
    assert_eq!(
        codes("<cfquery>select <cfhttp url=\"x\">1</cfquery>"),
        [] as [&str; 0]
    );
    assert_eq!(
        codes("<cfquery>select <cfhttp url=\"x\">1"),
        ["cfml-unclosed-tag"]
    );

    // cfftp is written both ways in the wild — `<cfftp … />` and a bare `<cfftp …>`, sometimes
    // within the same file — and its end tag is never used at all.
    assert_eq!(
        codes("<cfftp action=\"open\" connection=\"c\" />"),
        [] as [&str; 0]
    );
    assert_eq!(
        codes("<cfftp action=\"putFile\" connection=\"c\">"),
        [] as [&str; 0]
    );
    assert_eq!(codes("</cfftp>"), ["cfml-unexpected-close-tag"]);
}

/// Every structural diagnostic our plugin reports across the whole Danone tree — used to spot
/// false-positive classes, not individual files.
#[test]
#[ignore = "reads local fixtures outside the repository"]
fn local_audit_structural_diagnostics() {
    use std::collections::BTreeMap;
    let root = "/Users/asepkomarudin/Office/dataon_code/sf7/Danone";
    let opts = DiagnosticOptions::default();
    let mut by_code: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    let mut files = 0usize;
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if matches!(
                p.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref(),
                Some("cfm" | "cfc" | "cfml" | "cfs")
            ) {
                out.push(p);
            }
        }
    }
    let mut paths = Vec::new();
    walk(std::path::Path::new(root), &mut paths);
    for p in &paths {
        let Ok(src) = std::fs::read_to_string(p) else { continue };
        files += 1;
        let l = lex(&src, false);
        for d in diagnostics_with_options(&src, &l, CfmlEngine::All, &opts) {
            let ln = d.span.start.line + 1;
            by_code
                .entry(d.code)
                .or_default()
                .push(format!("{}:{}: {}", p.display(), ln, d.message));
        }
    }
    println!("scanned {files} files, {} diagnostics", by_code.values().map(Vec::len).sum::<usize>());
    for (code, hits) in &by_code {
        println!("\n== {code} ({})", hits.len());
        for h in hits.iter().take(8) {
            println!("   {h}");
        }
        if hits.len() > 8 {
            println!("   … {} more", hits.len() - 8);
        }
    }
    // One hit is a *true* positive, verified against Lucee 5.3.7: that file is missing the `>`
    // that closes `<cfset …>` on line 20, so the engine itself rejects it with
    // "tag [cfset] is not closed". Anything else is a false positive of ours.
    const KNOWN_BROKEN: &[&str] =
        &["soulbackend/main/src/report/py/SFRGenericStatutoryReport.cfm"];
    let false_positives: Vec<&String> = by_code
        .values()
        .flatten()
        .filter(|hit| !KNOWN_BROKEN.iter().any(|p| hit.contains(p)))
        .collect();
    assert!(
        false_positives.is_empty(),
        "structural false positives remain: {false_positives:#?}"
    );
}
