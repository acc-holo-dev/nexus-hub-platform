CREATE TABLE ops.storage_limits (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    max_total_bytes bigint NOT NULL CHECK (max_total_bytes > 0),
    max_total_files bigint NOT NULL CHECK (max_total_files > 0),
    max_owner_bytes bigint NOT NULL CHECK (max_owner_bytes > 0),
    max_owner_files bigint NOT NULL CHECK (max_owner_files > 0)
);

INSERT INTO ops.storage_limits (singleton, max_total_bytes, max_total_files, max_owner_bytes, max_owner_files)
VALUES (true, 2147483648, 4096, 134217728, 128);
