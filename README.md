# ext4

The ext4 file server package and its test oracle. `ext4/` carries `ext4_server`, its `rsext4`
adapter `rsext4_volume`, and the server program `ext4_server_program` with its `ext4_formatter`
binary. `ext4-oracle/` carries `ext4_oracle` and its fuzz workspace `ext4_oracle_fuzz`, which
judge the server against `debugfs` and `e2fsck`.

Both packages are dual licensed `MIT OR Apache-2.0` and publish nothing.
