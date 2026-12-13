// Non-ANSI ports, defparam, specify, UDP, attributes, strengths.
// FerriteEDA test corpus (Apache-2.0 OR MIT).
`celldefine
primitive mux_udp (o, s, a, b);
    output o; input s, a, b;
    table 0 1 ? : 1 ; 0 0 ? : 0 ; 1 ? 1 : 1 ; 1 ? 0 : 0 ; endtable
endprimitive
`endcelldefine

(* keep, src = "legacy.v:9" *)
module legacy (q, {d0, d1}, .clk(c), en);
    output reg q;
    input d0, d1, c, en;
    wire (strong0, weak1) w = d0 & d1;
    tri1 [1:0] t;
    supply0 gnd;
    specify
        (c => q) = (1.0, 2.0);
        $setup(d0, posedge c, 1);
    endspecify
    always @(posedge c)
        if (en) q <= (* parallel_case *) w;
    bufif1 #(1, 2) b0 (t[0], d0, en);
    nand (weak0, strong1) #3 (t[1], d0, d1);
    sub s ();
    defparam s.P = 3, s.Q = 4;
endmodule

module sub; parameter P = 1, Q = 2; endmodule
