// Counter with ANSI ports, header parameters and an async reset.
// FerriteEDA test corpus (Apache-2.0 OR MIT).
`timescale 1ns / 1ps
`default_nettype none
`include "defs.vh"
`include "defs.vh"

module counter #(
    parameter WIDTH = `WIDTH,
    parameter [WIDTH-1:0] INIT = {WIDTH{1'b0}},
    localparam TOP = (1 << WIDTH) - 1
) (
    input  wire             clk,
    input  wire             rst_n,
    input  wire             en,
    output reg  [WIDTH-1:0] count,
    output wire             wrap
);
    assign wrap = en && (count == TOP[WIDTH-1:0]);

    always @(posedge clk or negedge rst_n) begin : seq
        if (!rst_n)
            count <= INIT;
        else if (en)
            count <= count + {{(WIDTH-1){1'b0}}, 1'b1};
    end
endmodule

`default_nettype wire
