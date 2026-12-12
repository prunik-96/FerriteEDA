// Shared definitions for the checked-in corpus (FerriteEDA, Apache-2.0 OR MIT).
`ifndef DEFS_VH
`define DEFS_VH
`define WIDTH 8
`define MAX(a, b) ((a) > (b) ? (a) : (b))
`define REG(name, w = `WIDTH) reg [w-1:0] name
`endif
