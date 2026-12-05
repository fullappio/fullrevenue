-- Daily chart rollups built in customer batches (revenuedot/revenuedot#146, upstream migration
-- 0049): a paused build keeps its place (the last customer id of the batches added so far) and its
-- running total (each day's summed values, JSON) instead of the next day to build. The old
-- `build_from_ms` column stays (unused): SQLite tables are not rebuilt for a dropped column.
ALTER TABLE "chart_rollup_state" ADD COLUMN "build_cursor" TEXT;
ALTER TABLE "chart_rollup_state" ADD COLUMN "build_partial" TEXT;
