// Off-chain mirrors must match programs/settlepeg/src/math.rs exactly.
import { test } from "node:test";
import assert from "node:assert/strict";
import { marginPerLot, observationBucket, PROGRAM_ERRORS } from "../src/lib/settlepeg.ts";

test("marginPerLot includes the worst-case adverse basis loss (math.rs margin_per_lot)", () => {
  // cap 150, max basis 500 ticks * $0.01 = $5, IM 10%: ceil(((150+5)*0.1 + 5) / 1000) per lot
  assert.equal(marginPerLot({ maxSettlementPriceE6: 150_000_000n, maxBasisTicks: 500n, tickSizeE6: 10_000n, initialMarginBps: 1000 }), 20_500n);
  assert.equal(marginPerLot({ maxSettlementPriceE6: 180_000_000n, maxBasisTicks: -500n, tickSizeE6: 10_000n, initialMarginBps: 1000 }), 23_500n);
});

test("observationBucket mirrors math.rs observation_bucket", () => {
  const mk = { fixingStartTs: 1000n, fixingEndTs: 1300n, observationBuckets: 10 };
  assert.equal(observationBucket(mk, 999n), null);
  assert.equal(observationBucket(mk, 1000n), 0);
  assert.equal(observationBucket(mk, 1029n), 0);
  assert.equal(observationBucket(mk, 1030n), 1);
  assert.equal(observationBucket(mk, 1299n), 9);
  assert.equal(observationBucket(mk, 1300n), null);
});

test("new program errors are mapped", () => {
  assert.equal(PROGRAM_ERRORS[6051][0], "OracleFromFuture");
  assert.equal(PROGRAM_ERRORS[6052][0], "ObservationBucketTaken");
  assert.equal(PROGRAM_ERRORS[6053][0], "PostPrintMarkRequired");
  assert.equal(PROGRAM_ERRORS[6054][0], "HouseUndercapitalized");
});
