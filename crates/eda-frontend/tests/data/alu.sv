// SystemVerilog subset: logic, typedef enum, packed arrays, always_*.
// FerriteEDA test corpus (Apache-2.0 OR MIT).
typedef enum logic [1:0] { ADD, SUB, AND_, OR_ = 2'd3 } op_t;
typedef logic [3:0][7:0] word_t;

module alu (
    input  logic        clk,
    input  logic        rst,
    input  op_t         op,
    input  word_t       a,
    input  word_t       b,
    output logic [31:0] y,
    output logic        zero
);
    logic [31:0] r;
    int unsigned n;
    bit [7:0] lanes [4];
    byte signed sb;

    always_comb begin
        r = '0;
        unique case (op)
            ADD: r = a + b;
            SUB: r = a - b;
            AND_: r = a & b;
            default: r = a | b;
        endcase
        for (int i = 0; i < 4; i++) lanes[i] = r[i*8 +: 8];
        sb = 8'(r) >>> 1;
        n = 32'(signed'(sb));
    end

    always_ff @(posedge clk) begin
        if (rst) y <= '0;
        else begin
            y <= r;
            y[3:0] <= a[0][3:0];
        end
    end

    always_latch if (!clk) zero = (y == '0) ? '1 : 1'b0;
endmodule : alu
