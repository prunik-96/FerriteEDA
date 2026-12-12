//! One test per construct family: the AST has the expected shape.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_core::{Diagnostic, FileId, Severity};
use eda_frontend::ast::{
    AlwaysKind, Ast, CaseKind, ConnKind, DeclKind, DimKind, Edge, ExprId, ExprKind, GateKind,
    ItemId, ItemKind, NetKind, PortDir, SliceKind, SourceUnit, Stmt, StmtId, StmtKind, TimingKind,
    TypeKind,
};
use eda_frontend::print::expr_to_string;
use eda_frontend::{Language, NoIncludes, PreprocessOptions, parse_source};

fn parse_lang(src: &str, lang: Language) -> (SourceUnit, Vec<Diagnostic>) {
    let opts = PreprocessOptions {
        language: Some(lang),
        ..PreprocessOptions::default()
    };
    let p = parse_source(FileId::from_raw(0), "t.v", src, &opts, &mut NoIncludes);
    (p.unit, p.diagnostics)
}

fn parse_ok(src: &str, lang: Language) -> SourceUnit {
    let (u, d) = parse_lang(src, lang);
    let errs: Vec<_> = d.iter().filter(|d| d.severity == Severity::Error).collect();
    assert!(errs.is_empty(), "unexpected errors: {errs:#?}");
    u
}

fn v(src: &str) -> SourceUnit {
    parse_ok(src, Language::Verilog2005)
}

fn sv(src: &str) -> SourceUnit {
    parse_ok(src, Language::SystemVerilog)
}

fn items<'a>(u: &'a SourceUnit, module: &str) -> Vec<&'a eda_frontend::ast::Item> {
    let m = u.module(module).expect("module");
    u.ast
        .list(m.items)
        .iter()
        .map(|&i| &u.ast.items[i])
        .collect()
}

fn s(ast: &Ast, e: ExprId) -> String {
    expr_to_string(ast, e)
}

/// The expression of `assign <lhs> = <rhs>;` (first assignment) of item `i`.
fn assign_rhs(u: &SourceUnit, item: &eda_frontend::ast::Item) -> String {
    let ItemKind::ContAssign { assigns, .. } = item.kind else {
        panic!("not an assign: {:?}", item.kind)
    };
    let a = u.ast.net_assigns[u.ast.list(assigns)[0]];
    s(&u.ast, a.rhs)
}

fn body(_u: &SourceUnit, item: &eda_frontend::ast::Item) -> StmtId {
    match item.kind {
        ItemKind::Always { body, .. } | ItemKind::Initial(body) => body,
        k => panic!("not a process: {k:?}"),
    }
}

fn stmt(u: &SourceUnit, s: StmtId) -> &Stmt {
    &u.ast.stmts[s]
}

#[test]
fn ansi_module_with_parameters() {
    let u = v(
        "module m #(parameter W = 8, parameter [3:0] K = 4'hA, localparam L = W*2)
               (input wire clk, input [W-1:0] a, b, output reg [W:0] y, inout signed [1:0] z);
               endmodule",
    );
    let m = u.module("m").unwrap();
    assert!(m.ansi);
    let params: Vec<_> = u.ast.list(m.params).to_vec();
    assert_eq!(params.len(), 3);
    let ItemKind::Decl(d) = u.ast.items[params[1]].kind else {
        panic!()
    };
    assert_eq!(d.kind, DeclKind::Param);
    assert_eq!(u.ast.types[d.ty].packed.len(), 1);
    let ItemKind::Decl(d) = u.ast.items[params[2]].kind else {
        panic!()
    };
    assert_eq!(d.kind, DeclKind::Localparam);
    let ports: Vec<_> = u
        .ast
        .list(m.ports)
        .iter()
        .map(|&p| u.ast.ports[p])
        .collect();
    assert_eq!(ports.len(), 5);
    assert_eq!(ports[0].net, Some(NetKind::Wire));
    // `b` inherits direction and type from `a`.
    assert_eq!(ports[2].dir, Some(PortDir::Input));
    assert_eq!(ports[2].ty, ports[1].ty);
    assert_eq!(ports[3].dir, Some(PortDir::Output));
    assert!(ports[3].var);
    assert_eq!(u.ast.types[ports[3].ty].kind, TypeKind::Reg);
    assert_eq!(ports[4].dir, Some(PortDir::Inout));
    assert!(u.ast.types[ports[4].ty].signing.is_some());
}

#[test]
fn non_ansi_module() {
    let u = v("module m(a, b[1:0], {c, d}, .e(f), ); input a; output [1:0] b; endmodule");
    let m = u.module("m").unwrap();
    assert!(!m.ansi);
    let ports: Vec<_> = u
        .ast
        .list(m.ports)
        .iter()
        .map(|&p| u.ast.ports[p])
        .collect();
    assert_eq!(ports.len(), 5);
    assert_eq!(u.ast.name(ports[0].name.unwrap().name), "a");
    assert!(ports[1].name.is_none() && ports[1].expr.is_some());
    assert!(matches!(
        u.ast.exprs[ports[2].expr.unwrap()].kind,
        ExprKind::Concat(_)
    ));
    assert_eq!(u.ast.name(ports[3].name.unwrap().name), "e");
    assert!(ports[4].name.is_none() && ports[4].expr.is_none());
    let it = items(&u, "m");
    assert!(matches!(it[0].kind, ItemKind::PortDecl(p) if p.dir == PortDir::Input));
}

#[test]
fn nets_variables_and_declarations() {
    let u = v(
        "module m; wire [7:0] a, b = 8'd3; wand w; tri1 t; supply1 vdd;
               reg r; reg [3:0] mem [0:15]; integer i; real x; time tm; genvar g;
               wire #(1,2) dl; trireg (small) tr; event ev;
               parameter integer P = 3; localparam signed [7:0] Q = -1;
               endmodule",
    );
    let it = items(&u, "m");
    let kinds: Vec<DeclKind> = it
        .iter()
        .map(|i| match i.kind {
            ItemKind::Decl(d) => d.kind,
            k => panic!("{k:?}"),
        })
        .collect();
    let net = DeclKind::Net;
    let var = DeclKind::Var;
    assert_eq!(
        kinds,
        [
            net(NetKind::Wire),
            net(NetKind::Wand),
            net(NetKind::Tri1),
            net(NetKind::Supply1),
            var,
            var,
            var,
            var,
            var,
            DeclKind::Genvar,
            net(NetKind::Wire),
            net(NetKind::Trireg),
            var,
            DeclKind::Param,
            DeclKind::Localparam
        ]
    );
    let ItemKind::Decl(d) = it[0].kind else {
        panic!()
    };
    let names = u.ast.list(d.names);
    assert_eq!(names.len(), 2);
    assert!(u.ast.decls[names[1]].init.is_some());
    let ItemKind::Decl(d) = it[5].kind else {
        panic!()
    };
    let mem = u.ast.decls[u.ast.list(d.names)[0]];
    assert_eq!(mem.dims.len(), 1);
    let ItemKind::Decl(d) = it[10].kind else {
        panic!()
    };
    assert_eq!(u.ast.list(u.ast.delays[d.delay.unwrap()].values).len(), 2);
}

#[test]
fn continuous_assign_and_processes() {
    let u = v("module m(input c, r, d, output reg q, output y);
               assign #2 y = d, z = ~d;
               always @(posedge c or negedge r) if (!r) q <= 0; else q <= d;
               always @* q = d; always @(*) q = d; always @(c, d) q = d;
               initial q = 0;
               endmodule");
    let it = items(&u, "m");
    let ItemKind::ContAssign { delay, assigns } = it[0].kind else {
        panic!()
    };
    assert!(delay.is_some());
    assert_eq!(assigns.len(), 2);
    let st = stmt(&u, body(&u, it[1]));
    let StmtKind::Timed { timing, body: b } = st.kind else {
        panic!("{:?}", st.kind)
    };
    let TimingKind::Event(evs) = u.ast.timings[timing].kind else {
        panic!()
    };
    let edges: Vec<Edge> = u
        .ast
        .list(evs)
        .iter()
        .map(|&e| u.ast.events[e].edge)
        .collect();
    assert_eq!(edges, [Edge::Pos, Edge::Neg]);
    let StmtKind::If { else_s, .. } = stmt(&u, b).kind else {
        panic!()
    };
    let StmtKind::Assign { nonblocking, .. } = stmt(&u, else_s.unwrap()).kind else {
        panic!()
    };
    assert!(nonblocking);
    for i in [2, 3] {
        let StmtKind::Timed { timing, .. } = stmt(&u, body(&u, it[i])).kind else {
            panic!()
        };
        assert_eq!(u.ast.timings[timing].kind, TimingKind::Star);
    }
    let StmtKind::Timed { timing, .. } = stmt(&u, body(&u, it[4])).kind else {
        panic!()
    };
    assert!(matches!(u.ast.timings[timing].kind, TimingKind::Event(l) if l.len() == 2));
    assert!(matches!(it[5].kind, ItemKind::Initial(_)));
}

#[test]
fn statements() {
    let u = v("module m; reg [7:0] a; integer i;
        initial begin : blk
            a = 0; a <= 1; a = #5 2; a <= @(posedge a[0]) 3;
            if (a) a = 1; else if (a > 2) a = 2; else a = 3;
            case (a) 0, 1: a = 4; default: a = 5; endcase
            casex (a) 8'b1xxx_xxxx: ; endcase
            casez (a) 8'b1???_????: a = 1; endcase
            for (i = 0; i < 4; i = i + 1) a = a + i;
            while (a < 10) a = a + 1;
            repeat (3) a = a - 1;
            forever #1 a = ~a;
            fork a = 1; join
            wait (a) a = 0;
            #3; @(a);
            $display(\"%d\", a); $finish;
            disable blk;
            -> ev;
            force a = 1; release a;
        end
        endmodule");
    let it = items(&u, "m");
    let st = stmt(&u, body(&u, it[2]));
    let StmtKind::Block { label, stmts, par } = st.kind else {
        panic!()
    };
    assert!(par.is_none());
    assert_eq!(u.ast.name(label.unwrap().name), "blk");
    let kinds: Vec<&'static str> = u
        .ast
        .list(stmts)
        .iter()
        .map(|&s| match u.ast.stmts[s].kind {
            StmtKind::Assign {
                timing: Some(_), ..
            } => "assign_t",
            StmtKind::Assign { .. } => "assign",
            StmtKind::If { .. } => "if",
            StmtKind::Case {
                kind: CaseKind::Case,
                ..
            } => "case",
            StmtKind::Case {
                kind: CaseKind::Casex,
                ..
            } => "casex",
            StmtKind::Case {
                kind: CaseKind::Casez,
                ..
            } => "casez",
            StmtKind::For { .. } => "for",
            StmtKind::While { .. } => "while",
            StmtKind::Repeat { .. } => "repeat",
            StmtKind::Forever(_) => "forever",
            StmtKind::Block { par: Some(_), .. } => "fork",
            StmtKind::Wait { .. } => "wait",
            StmtKind::Timed { .. } => "timed",
            StmtKind::Expr(_) => "call",
            StmtKind::Disable(_) => "disable",
            StmtKind::Trigger(_) => "trigger",
            StmtKind::ProcAssign { .. } => "proc",
            k => panic!("{k:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "assign", "assign", "assign_t", "assign_t", "if", "case", "casex", "casez", "for",
            "while", "repeat", "forever", "fork", "wait", "timed", "timed", "call", "call",
            "disable", "trigger", "proc", "proc"
        ]
    );
    // else-if chain
    let StmtKind::If { else_s, .. } = u.ast.stmts[u.ast.list(stmts)[4]].kind else {
        panic!()
    };
    assert!(matches!(
        u.ast.stmts[else_s.unwrap()].kind,
        StmtKind::If {
            else_s: Some(_),
            ..
        }
    ));
    let StmtKind::Case { items: ci, .. } = u.ast.stmts[u.ast.list(stmts)[5]].kind else {
        panic!()
    };
    let ci: Vec<_> = u
        .ast
        .list(ci)
        .iter()
        .map(|&c| u.ast.case_items[c])
        .collect();
    assert_eq!(ci[0].labels.len(), 2);
    assert!(ci[1].labels.is_empty());
}

#[test]
fn expressions_and_precedence() {
    let u = v("module m; assign y = a + b * c ** d - e;
        assign y = a | b & c ^ d;
        assign y = a || b && c == d < e << f;
        assign y = -a ** 2;
        assign y = a ? b : c ? d : e;
        assign y = a ? b ? c : d : e;
        assign y = {a, b[3:0], {2{c, d}}, 4'b10x_z, 'hF, 8'sd5};
        assign y = x[i +: 4] ^ x[j -: 2] ~^ x[1];
        assign y = f(a, g(b), $clog2(c)) + $time;
        assign y = ~&a | ~|b ^ ^c;
        assign y = a.b[2].c;
        assign y = (a:b:c);
        endmodule");
    let it = items(&u, "m");
    let got: Vec<String> = it.iter().map(|i| assign_rhs(&u, i)).collect();
    assert_eq!(got[0], "((a + (b * (c ** d))) - e)");
    assert_eq!(got[1], "(a | ((b & c) ^ d))");
    assert_eq!(got[2], "(a || (b && (c == (d < (e << f)))))");
    assert_eq!(got[3], "((-a) ** 2)");
    assert_eq!(got[4], "(a ? b : (c ? d : e))");
    assert_eq!(got[5], "(a ? (b ? c : d) : e)");
    assert_eq!(got[6], "{a, b[3:0], {2{c, d}}, 4'b10x_z, 'hF, 8'sd5}");
    assert_eq!(got[7], "((x[i+:4] ^ x[j-:2]) ~^ x[1])");
    assert_eq!(got[8], "(f(a, g(b), $clog2(c)) + $time)");
    assert_eq!(got[9], "((~&a) | ((~|b) ^ (^c)))");
    assert_eq!(got[10], "a.b[2].c");
    assert_eq!(got[11], "(a:b:c)");
    let ItemKind::ContAssign { assigns, .. } = it[7].kind else {
        panic!()
    };
    let rhs = u.ast.net_assigns[u.ast.list(assigns)[0]].rhs;
    let ExprKind::Binary { lhs, .. } = u.ast.exprs[rhs].kind else {
        panic!()
    };
    let ExprKind::Binary { lhs: l2, .. } = u.ast.exprs[lhs].kind else {
        panic!()
    };
    assert!(matches!(
        u.ast.exprs[l2].kind,
        ExprKind::Slice {
            kind: SliceKind::PlusUp,
            ..
        }
    ));
}

#[test]
fn numbers() {
    let u = v(
        "module m; assign y = 8'hFF + 'b1 + 12 + 4'sb1010 + 1.5 + 2e3 + 16 'h 1_F + \"s\"; endmodule",
    );
    let it = items(&u, "m");
    assert_eq!(
        assign_rhs(&u, it[0]),
        "(((((((8'hFF + 'b1) + 12) + 4'sb1010) + 1.5) + 2e3) + 16'h1_F) + \"s\")"
    );
    let (_, d) = parse_lang(
        "module m; assign y = 4'b102; assign z = 0'd1; endmodule",
        Language::Verilog2005,
    );
    assert_eq!(
        d.iter()
            .filter(|d| d.code.as_deref() == Some("V0203"))
            .count(),
        2
    );
}

#[test]
fn instances_and_gates() {
    let u = v("module m; sub #(.W(4), .D()) u0 (.a(x), .b(), .c); sub #(1, 2) u1 (x, , y), u2 (z);
               sub u3 [3:0] (.a(v)); sub #5 u4 ();
               and g0 (o, a, b), (o2, c, d); nand #(1) (o3, a); bufif0 (strong0, pull1) b1 (o4, i, e);
               pullup (w); nmos n0 (o, i, g);
               endmodule");
    let it = items(&u, "m");
    let ItemKind::Instance {
        module,
        params,
        instances,
    } = it[0].kind
    else {
        panic!()
    };
    assert_eq!(u.ast.name(module.name), "sub");
    let ps: Vec<_> = u.ast.list(params).iter().map(|&c| u.ast.conns[c]).collect();
    assert_eq!(ps[0].kind, ConnKind::Named);
    assert!(ps[1].expr.is_none());
    let inst = u.ast.insts[u.ast.list(instances)[0]];
    let cs: Vec<_> = u
        .ast
        .list(inst.conns)
        .iter()
        .map(|&c| u.ast.conns[c].kind)
        .collect();
    assert_eq!(cs, [ConnKind::Named, ConnKind::Named, ConnKind::Implicit]);
    let ItemKind::Instance {
        instances, params, ..
    } = it[1].kind
    else {
        panic!()
    };
    assert_eq!(params.len(), 2);
    assert_eq!(instances.len(), 2);
    let inst = u.ast.insts[u.ast.list(instances)[0]];
    assert!(u.ast.conns[u.ast.list(inst.conns)[1]].expr.is_none());
    let ItemKind::Instance { instances, .. } = it[2].kind else {
        panic!()
    };
    assert_eq!(u.ast.insts[u.ast.list(instances)[0]].dims.len(), 1);
    assert!(matches!(it[3].kind, ItemKind::Instance { params, .. } if params.len() == 1));
    let gates: Vec<GateKind> = it[4..]
        .iter()
        .map(|i| match i.kind {
            ItemKind::Gate { kind, .. } => kind,
            k => panic!("{k:?}"),
        })
        .collect();
    assert_eq!(
        gates[..4],
        [
            GateKind::And,
            GateKind::Nand,
            GateKind::Bufif0,
            GateKind::Pullup
        ]
    );
    assert!(matches!(gates[4], GateKind::Switch(_)));
    let ItemKind::Gate { instances, .. } = it[4].kind else {
        panic!()
    };
    assert_eq!(instances.len(), 2);
}

#[test]
fn generate_constructs() {
    let u = v("module m; genvar i;
        generate for (i = 0; i < 4; i = i + 1) begin : g wire w; end endgenerate
        for (genvar j = 0; j < 2; j++) assign x[j] = 1;
        if (P) begin : a wire q; end else if (Q) wire r; else begin end
        case (P) 0: wire c0; 1, 2: begin : b wire c1; end default: ; endcase
        begin : named wire n; end
        endmodule");
    let it = items(&u, "m");
    let ItemKind::Generate(region) = it[1].kind else {
        panic!("{:?}", it[1].kind)
    };
    let ItemKind::GenFor { body, step, .. } = u.ast.items[u.ast.list(region)[0]].kind else {
        panic!()
    };
    assert!(step.op.is_some());
    assert!(matches!(
        u.ast.items[body].kind,
        ItemKind::GenBlock { label: Some(_), .. }
    ));
    let ItemKind::GenFor {
        declares_genvar,
        step,
        body,
        ..
    } = it[2].kind
    else {
        panic!()
    };
    assert!(declares_genvar && step.op.is_none() && step.inc);
    assert!(matches!(
        u.ast.items[body].kind,
        ItemKind::ContAssign { .. }
    ));
    let ItemKind::GenIf { else_item, .. } = it[3].kind else {
        panic!()
    };
    assert!(matches!(
        u.ast.items[else_item.unwrap()].kind,
        ItemKind::GenIf {
            else_item: Some(_),
            ..
        }
    ));
    let ItemKind::GenCase { arms, .. } = it[4].kind else {
        panic!()
    };
    let arms: Vec<_> = u
        .ast
        .list(arms)
        .iter()
        .map(|&a| u.ast.gen_arms[a])
        .collect();
    assert_eq!(arms.len(), 3);
    assert_eq!(arms[1].labels.len(), 2);
    assert!(arms[2].labels.is_empty());
    assert!(matches!(
        it[5].kind,
        ItemKind::GenBlock { label: Some(_), .. }
    ));
}

#[test]
fn functions_and_tasks() {
    let u = v("module m;
        function [7:0] f; input [7:0] a; input b; reg t; begin t = b; f = a; end endfunction
        function automatic integer g(input integer x, y); g = x + y; endfunction : g
        function signed [3:0] h(input [3:0] a); return a; endfunction
        task t; input a; output b; begin b = a; end endtask
        task automatic t2(input a, output b); #1 b = a; endtask
        endmodule");
    let it = items(&u, "m");
    let ItemKind::Function(f) = it[0].kind else {
        panic!()
    };
    assert_eq!(f.decls.len(), 3);
    assert_eq!(f.body.len(), 1);
    assert_eq!(u.ast.types[f.ret].packed.len(), 1);
    let ItemKind::Function(g) = it[1].kind else {
        panic!()
    };
    assert!(g.automatic && g.end_label.is_some());
    assert_eq!(g.ports.len(), 2);
    assert_eq!(u.ast.types[g.ret].kind, TypeKind::Integer);
    assert!(matches!(it[2].kind, ItemKind::Function(h) if u.ast.types[h.ret].signing.is_some()));
    let ItemKind::Task(t) = it[3].kind else {
        panic!()
    };
    assert_eq!(t.decls.len(), 2);
    let ItemKind::Task(t2) = it[4].kind else {
        panic!()
    };
    let ports: Vec<_> = u
        .ast
        .list(t2.ports)
        .iter()
        .map(|&p| u.ast.ports[p].dir)
        .collect();
    assert_eq!(ports, [Some(PortDir::Input), Some(PortDir::Output)]);
}

#[test]
fn systemverilog_subset() {
    let u = sv("typedef enum logic [1:0] {A, B = 2'd2, C} st_t;
        typedef logic [3:0][7:0] w_t;
        module m(input logic clk, input w_t din, output st_t s, output int n);
            logic [1:0][3:0] p;
            bit [7:0] b; byte y; int i; shortint si; longint li;
            st_t cur;
            always_ff @(posedge clk) cur <= B;
            always_comb begin p = '0; p[1] = '1; n = int'(din[0]); i++; i += 2; end
            always_latch if (clk) b = 8'(din);
            initial begin for (int k = 0; k < 2; k++) y = y << 1; unique case (cur) A: ; endcase end
        endmodule : m");
    let top: Vec<_> = u
        .ast
        .list(u.items)
        .iter()
        .map(|&i| u.ast.items[i].kind)
        .collect();
    let ItemKind::Typedef { ty, .. } = top[0] else {
        panic!()
    };
    let TypeKind::Enum { members, base } = u.ast.types[ty].kind else {
        panic!()
    };
    assert_eq!(members.len(), 3);
    assert_eq!(u.ast.types[base].kind, TypeKind::Logic);
    let ItemKind::Typedef { ty, .. } = top[1] else {
        panic!()
    };
    assert_eq!(u.ast.types[ty].packed.len(), 2);
    let m = u.module("m").unwrap();
    assert!(m.end_label.is_some());
    let ports: Vec<_> = u
        .ast
        .list(m.ports)
        .iter()
        .map(|&p| u.ast.ports[p])
        .collect();
    assert!(matches!(u.ast.types[ports[1].ty].kind, TypeKind::Named(_)));
    assert!(ports[2].var, "output with a data type is a variable");
    assert!(!ports[0].var, "input logic is a net");
    let it = items(&u, "m");
    let kinds: Vec<AlwaysKind> = it
        .iter()
        .filter_map(|i| match i.kind {
            ItemKind::Always { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, [AlwaysKind::Ff, AlwaysKind::Comb, AlwaysKind::Latch]);
    let ItemKind::Decl(d) = it[0].kind else {
        panic!()
    };
    assert_eq!(u.ast.types[d.ty].packed.len(), 2);
    let types: Vec<TypeKind> = it[1..7]
        .iter()
        .map(|i| match i.kind {
            ItemKind::Decl(d) => u.ast.types[d.ty].kind,
            k => panic!("{k:?}"),
        })
        .collect();
    assert!(matches!(
        types[..],
        [
            TypeKind::Bit,
            TypeKind::Byte,
            TypeKind::Int,
            TypeKind::Shortint,
            TypeKind::Longint,
            TypeKind::Named(_)
        ]
    ));
}

#[test]
fn sv_keywords_are_identifiers_in_verilog() {
    let u = v("module m(input [2:0] bit, output logic); assign logic = bit[0]; endmodule");
    assert_eq!(u.ast.list(u.module("m").unwrap().ports).len(), 2);
}

#[test]
fn attributes() {
    let u = v("(* top, w = 3 *) module m; (* keep *) wire w; always @* (* full_case *) case (w) default: ; endcase
               assign y = a + (* op *) b; endmodule");
    let m = u.module("m").unwrap();
    assert_eq!(m.attrs.len(), 2);
    let it = items(&u, "m");
    assert_eq!(it[0].attrs.len(), 1);
    let StmtKind::Timed { body: b, .. } = stmt(&u, body(&u, it[1])).kind else {
        panic!()
    };
    assert_eq!(stmt(&u, b).attrs.len(), 1);
}

#[test]
fn skipped_constructs_warn() {
    let (u, d) = parse_lang(
        "primitive p(o, a); output o; input a; table 0 : 1; endtable endprimitive
         module m(input a, output b); specify (a => b) = 1; endspecify endmodule",
        Language::Verilog2005,
    );
    assert!(d.iter().all(|d| d.severity == Severity::Warning));
    assert_eq!(d.len(), 2);
    let top: Vec<ItemId> = u.ast.list(u.items).to_vec();
    assert!(matches!(u.ast.items[top[0]].kind, ItemKind::Primitive(_)));
    assert!(matches!(items(&u, "m")[0].kind, ItemKind::Specify));
}

#[test]
fn assertions() {
    let u = v("module m(input c, a); always @(posedge c) begin assert (a); assert (a) else $error(\"x\"); end
               assert property (a == 1); endmodule");
    let it = items(&u, "m");
    assert!(matches!(it[1].kind, ItemKind::Assertion { .. }));
}

#[test]
fn dims_of_unpacked_size() {
    let u = sv("module m; reg [3:0] memory [16]; endmodule");
    let ItemKind::Decl(d) = items(&u, "m")[0].kind else {
        panic!()
    };
    let dims = u.ast.decls[u.ast.list(d.names)[0]].dims;
    assert!(matches!(
        u.ast.dims[u.ast.list(dims)[0]].kind,
        DimKind::Size(_)
    ));
}

#[test]
fn directive_state_is_recorded() {
    let u = v(
        "`default_nettype none\n`timescale 1ns/1ps\nmodule a; endmodule\n`resetall\nmodule b; endmodule\n`celldefine\nmodule c; endmodule",
    );
    let a = u.module("a").unwrap();
    assert_eq!(
        a.directives.default_nettype,
        eda_frontend::DefaultNettype::None
    );
    assert_eq!(u.ast.name(a.directives.timescale.unwrap()), "1ns/1ps");
    let b = u.module("b").unwrap();
    assert_eq!(b.directives, eda_frontend::DirectiveState::default());
    assert!(u.module("c").unwrap().directives.celldefine);
}
