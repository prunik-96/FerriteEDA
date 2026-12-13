// Generate constructs, instances, gates, functions and tasks.
// FerriteEDA test corpus (Apache-2.0 OR MIT).
module adder #(parameter N = 4) (a, b, cin, s, cout);
    input  [N-1:0] a, b;
    input          cin;
    output [N-1:0] s;
    output         cout;
    wire   [N:0]   c;
    assign c[0] = cin;
    genvar i;
    generate
        for (i = 0; i < N; i = i + 1) begin : bit_
            wire t;
            xor x0 (t, a[i], b[i]);
            xor x1 (s[i], t, c[i]);
            assign c[i+1] = (a[i] & b[i]) | (t & c[i]);
        end
    endgenerate
    assign cout = c[N];
endmodule

module top (input [7:0] x, y, input sel, output [7:0] z, output co);
    wire [7:0] s0, s1;
    wire c0, c1;
    adder #(.N(8)) u0 (.a(x), .b(y), .cin(1'b0), .s(s0), .cout(c0));
    adder #(8) u1 (x, ~y, 1'b1, s1, c1);
    assign z  = sel ? s1 : s0;
    assign co = sel ? c1 : c0;

    localparam MODE = 2;
    if (MODE == 1) begin : g1
        assign_dummy d ();
    end else if (MODE == 2) begin : g2
        wire w = ^x;
    end

    case (MODE)
        0, 1: begin : c01 wire q; end
        default: begin : cdef wire q; end
    endcase

    function [7:0] rev;
        input [7:0] v;
        integer k;
        begin
            for (k = 0; k < 8; k = k + 1)
                rev[7-k] = v[k];
        end
    endfunction

    function automatic integer clog2(input integer n);
        integer r;
        begin
            r = 0;
            while ((1 << r) < n) r = r + 1;
            clog2 = r;
        end
    endfunction

    task show;
        input [7:0] v;
        begin
            $display("v=%h rev=%h log=%0d", v, rev(v), clog2(v));
        end
    endtask

    reg [7:0] mem [0:15];
    reg [3:0] state;
    always @* begin
        case (state)
            4'b0000: state = 4'd1;
            4'b0001, 4'b0010: state = state + 1;
            default: state = 4'hx;
        endcase
        casez (x[3:0])
            4'b1???: state = 4'd8;
            4'b01??: state = 4'd4;
            default: ;
        endcase
    end

    initial begin : init
        integer j;
        repeat (2) @(posedge sel);
        for (j = 0; j < 16; j = j + 1) mem[j] = j[7:0];
        #10 show(mem[3]);
        state <= #1 4'd0;
        forever begin
            #5;
            if (z[7 -: 4] == y[0 +: 4]) disable init;
        end
    end
endmodule
