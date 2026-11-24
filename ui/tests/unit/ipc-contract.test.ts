import { describe, expect, it } from "vitest";
import samples from "./ipc-samples.json";
import {
  ContractError, decodeFetchPageRequest, decodeFetchTallRowsRequest, decodeFileSchema, decodeFilterNode, decodeFindQuery,
  decodeIpcError, decodeLayoutModel, decodeNativeEvent, decodeOpenFileRequest,
  decodeSetViewStateRequest, decodeStreamEvent, decodeTallRows, encodeDouble, encodeValue, decodeValue, decodeViewReady,
} from "../../src/ipc/decode";
import {
  DEFAULT_PAGE_SIZE, NATIVE_EVENT_NAME, PAGE_COLUMNS, toBigInt, type FilterNode,
} from "../../src/ipc/types";

// Samples are written by `cargo test -p timeline-reviewer-core` (crates/core/src/ipc.rs).
const BIG_TICKS = "638975232001234567";

// Every top-level sample key needs a decoder here, and every decoder a sample, so a sample
// added in Rust without a TypeScript check (or the reverse) fails.
const decoders: Record<string, (x: unknown) => unknown> = {
  openFileRequest: decodeOpenFileRequest,
  fileSchema: decodeFileSchema,
  setViewStateRequest: decodeSetViewStateRequest,
  setViewStateRequestFull: decodeSetViewStateRequest,
  viewReady: decodeViewReady,
  fetchPageRequest: decodeFetchPageRequest,
  fetchTallRowsRequest: decodeFetchTallRowsRequest,
  // The binary fetch_tall_rows response, as the byte array Rust wrote: two columns (SPEC 3.13, 3.14).
  tallRowsPayload: (x) => decodeTallRows(Uint8Array.from(x as number[]).buffer, 2),
  findQuery: decodeFindQuery,
  layoutModel: decodeLayoutModel,
  values: (x) => (x as unknown[]).map((v) => decodeValue(v)),
  filterNodes: (x) => Object.values(x as object).map((n) => decodeFilterNode(n)),
  pageColumns: (x) => expect(x).toEqual(Object.values(PAGE_COLUMNS)),
  nativeEventName: (x) => expect(x).toBe(NATIVE_EVENT_NAME),
  ipcErrorStale: decodeIpcError,
  ipcErrorUnknownFile: decodeIpcError,
  ipcErrorFailed: decodeIpcError,
  streamIngestProgress: decodeStreamEvent,
  streamViewReady: decodeStreamEvent,
  streamLog: decodeStreamEvent,
  streamStyleChanged: decodeStreamEvent,
  nativeMenu: decodeNativeEvent,
  nativeFilesOpened: decodeNativeEvent,
  nativeAppearanceChanged: decodeNativeEvent,
};

const clone = <T>(x: T): T => JSON.parse(JSON.stringify(x)) as T;

describe("IPC contract", () => {
  it("covers exactly the samples Rust writes", () => {
    expect(Object.keys(samples).sort()).toEqual(Object.keys(decoders).sort());
  });

  it("decodes every Rust sample through the strict decoders", () => {
    for (const [key, decode] of Object.entries(decoders)) {
      expect(() => decode((samples as Record<string, unknown>)[key]), key).not.toThrow();
    }
  });

  it("keeps the expected values", () => {
    expect(decodeOpenFileRequest(samples.openFileRequest).path).toBe("/tmp/a.csv");
    expect(decodeFileSchema(samples.fileSchema).columns[0]?.ty).toBe("uInt64");
    expect(decodeSetViewStateRequest(samples.setViewStateRequest).view.taggedOnly).toBe(false);
    expect(decodeViewReady(samples.viewReady).rowCount).toBe(2_000_000);
    expect(decodeFetchPageRequest(samples.fetchPageRequest).count).toBe(DEFAULT_PAGE_SIZE);
    expect(decodeIpcError(samples.ipcErrorUnknownFile).kind).toBe("unknownFile");
    const failed = decodeIpcError(samples.ipcErrorFailed);
    expect(failed.kind === "failed" && failed.message).toBe("boom");
    const menu = decodeNativeEvent(samples.nativeMenu);
    expect(menu).toEqual({ event: "menu", id: "file.open" });
    expect(decodeNativeEvent(samples.nativeAppearanceChanged)).toEqual({ event: "appearanceChanged", dark: true });
    const log = decodeStreamEvent(samples.streamLog);
    expect(log.event === "log" && log.message.level).toBe("warning");
    expect(decodeFindQuery(samples.findQuery).parser).toBe("exact");
    const layout = decodeLayoutModel(samples.layoutModel);
    expect(layout.formatVersion).toBe(1);
    expect(layout.groups).toEqual(["Channel"]);
    expect(layout.formatRules[0]?.appearance.background).toBe("#F3F1EA");
  });

  it("covers every FilterNode op", () => {
    const ops = Object.values(samples.filterNodes).map((n) => decodeFilterNode(n).op).sort();
    expect(ops).toEqual(
      ["and", "arithmetic", "between", "column", "compare", "function", "in", "isNull", "like",
        "literal", "not", "or", "unsupported"].sort(),
    );
    const fn = decodeFilterNode(samples.filterNodes.function) as Extract<FilterNode, { op: "function" }>;
    expect(fn.name).toBe("StartsWith");
  });

  it("carries ticks above 2^53 as exact strings, never as numbers", () => {
    const ticks = decodeValue(samples.values[6]);
    expect(ticks).toEqual({ t: "ticks", v: BIG_TICKS });
    // A double would round: this is the precision loss the string encoding prevents.
    expect(BigInt(Number(BIG_TICKS))).not.toBe(BigInt(BIG_TICKS));
    expect(toBigInt((ticks as { v: string }).v)).toBe(638975232001234567n);
    expect(decodeValue(samples.values[2])).toEqual({ t: "int64", v: "-9223372036854775808" });
    expect(decodeValue(samples.values[3])).toEqual({ t: "uInt64", v: "18446744073709551615" });
    // A JSON number in that position is rejected, even when it parses.
    expect(() => decodeValue({ t: "ticks", v: 638975232001234600 })).toThrow(ContractError);
    expect(() => decodeValue({ t: "uInt64", v: "18446744073709551616" })).toThrow(ContractError);
  });

  it("decodes and encodes non-finite doubles as the strings NaN, Infinity and -Infinity", () => {
    expect(samples.values[8]).toEqual({ t: "double", v: "NaN" });
    const [nan, inf, ninf] = [8, 9, 10].map((i) => decodeValue(samples.values[i]));
    expect(Number.isNaN((nan as { v: number }).v)).toBe(true);
    expect(inf).toEqual({ t: "double", v: Infinity });
    expect(ninf).toEqual({ t: "double", v: -Infinity });
    expect(decodeValue({ t: "double", v: 1.5 })).toEqual({ t: "double", v: 1.5 });
    expect(encodeDouble(NaN)).toBe("NaN");
    expect(encodeDouble(Infinity)).toBe("Infinity");
    expect(encodeDouble(-Infinity)).toBe("-Infinity");
    expect(encodeValue({ t: "double", v: -Infinity })).toEqual({ t: "double", v: "-Infinity" });
    expect(JSON.stringify(encodeValue({ t: "double", v: NaN }))).toBe('{"t":"double","v":"NaN"}');
    expect(() => decodeValue({ t: "double", v: "nan" })).toThrow(ContractError);
  });

  it("fails on added, renamed, or retyped fields", () => {
    const extra = clone(samples.layoutModel) as Record<string, unknown>;
    extra.surprise = 1;
    expect(() => decodeLayoutModel(extra)).toThrow(ContractError);

    const renamed = clone(samples.fetchPageRequest) as Record<string, unknown>;
    renamed.pageStart = renamed.start;
    delete renamed.start;
    expect(() => decodeFetchPageRequest(renamed)).toThrow(ContractError);

    const nested = clone(samples.filterNodes.function) as { args: Record<string, unknown>[] };
    nested.args[0]!.nme = nested.args[0]!.name;
    expect(() => decodeFilterNode(nested)).toThrow(ContractError);

    const badTag = clone(samples.nativeMenu) as Record<string, unknown>;
    badTag.event = "Menu";
    expect(() => decodeNativeEvent(badTag)).toThrow(ContractError);

    const retyped = clone(samples.viewReady) as Record<string, unknown>;
    retyped.rowCount = "2000000";
    expect(() => decodeViewReady(retyped)).toThrow(ContractError);
  });

  it("decodes the fetch_tall_rows request and payload exactly", () => {
    const req = decodeFetchTallRowsRequest(samples.fetchTallRowsRequest);
    expect(req).toEqual({ fileId: 7, generation: 3, columns: ["ZoneIdContents", "ZoneInfo"] });
    const [a, b] = decodeTallRows(Uint8Array.from(samples.tallRowsPayload).buffer, 2);
    expect([...a!.rows]).toEqual([3, 10, 2_000_000]);
    expect([...a!.lines]).toEqual([2, 7, 65_535]); // the Uint16 clamp is the last value
    expect(b!.rows.length).toBe(0);
    expect(samples.tallRowsPayload.length).toBe(4 + (4 + 3 * 6 + 2) + 4); // 6 bytes per tall row + framing
  });

  it("fails the fetch_tall_rows request on an added, renamed, or retyped key", () => {
    const extra = clone(samples.fetchTallRowsRequest) as Record<string, unknown>;
    extra.surprise = 1;
    expect(() => decodeFetchTallRowsRequest(extra)).toThrow(ContractError);
    const renamed = clone(samples.fetchTallRowsRequest) as Record<string, unknown>;
    renamed.zoneColumns = renamed.columns;
    delete renamed.columns;
    expect(() => decodeFetchTallRowsRequest(renamed)).toThrow(ContractError);
    const missing = clone(samples.fetchTallRowsRequest) as Record<string, unknown>;
    delete missing.generation;
    expect(() => decodeFetchTallRowsRequest(missing)).toThrow(ContractError);
    const retyped = clone(samples.fetchTallRowsRequest) as Record<string, unknown>;
    retyped.generation = "3";
    expect(() => decodeFetchTallRowsRequest(retyped)).toThrow(ContractError);
  });

  it("rejects malformed fetch_tall_rows payloads", () => {
    const good = Uint8Array.from(samples.tallRowsPayload);
    const buf = (b: Uint8Array) => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength) as ArrayBuffer;
    expect(() => decodeTallRows(buf(good), 3)).toThrow(ContractError); // wrong column count
    expect(() => decodeTallRows(buf(good.slice(0, good.length - 1)), 2)).toThrow(ContractError); // short
    expect(() => decodeTallRows(buf(Uint8Array.from([...good, 0])), 2)).toThrow(ContractError); // trailing byte
    const pad = good.slice();
    pad[26] = 1; // first padding byte of column 0
    expect(() => decodeTallRows(buf(pad), 2)).toThrow(ContractError);
    const unsorted = good.slice();
    new DataView(unsorted.buffer).setUint32(12, 10, true); // rows 3, 10, 2000000 -> 3, 10, 10
    new DataView(unsorted.buffer).setUint32(16, 10, true);
    expect(() => decodeTallRows(buf(unsorted), 2)).toThrow(ContractError);
    const oneLine = good.slice();
    new DataView(oneLine.buffer).setUint16(20, 1, true); // a "tall" row of 1 line
    expect(() => decodeTallRows(buf(oneLine), 2)).toThrow(ContractError);
    const hugeCount = good.slice();
    new DataView(hugeCount.buffer).setUint32(4, 0xffffffff, true); // K far past the buffer: no huge allocation
    expect(() => decodeTallRows(buf(hugeCount), 2)).toThrow(ContractError);
  });

  it("decodes the session paths of a filesOpened event", () => {
    const ev = decodeNativeEvent(samples.nativeFilesOpened);
    expect(ev).toMatchObject({ event: "filesOpened" });
    expect((ev as { sessions: string[] }).sessions).toEqual(["/tmp/s.tle_sess"]);
    expect((ev as { paths: string[] }).paths).toEqual(["/tmp/a.csv"]);
  });

  it("matches the Arrow page column names", () => {
    expect(PAGE_COLUMNS).toEqual({
      line: "__line", tag: "__tag", kind: "__kind", depth: "__depth", groupLabel: "__group_label",
      expanded: "__expanded", rowStyle: "__row_style", cellStyle: "__cell_style",
      highlights: "__highlights",
    });
  });
});
