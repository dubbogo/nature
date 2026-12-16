-- Phase 5 derived memory search index (spec section 13).
-- Markdown files remain authoritative; this index is rebuilt and never holds the source of truth.
CREATE VIRTUAL TABLE memory_fts USING fts5(
    memory_id UNINDEXED,
    kind UNINDEXED,
    title,
    body
);
