import { describe, expect, it } from "vitest";

import { type TreeRow, openRows, rowsToOpen } from "./tree-expansion";

// A row whose key is `key`. Its id is `key + offset`, as the ids of a tree
// differ from one parse to the next.
const tree = (offset: number) => {
  const row = (key: number, ...children: TreeRow[]): TreeRow => ({
    id: key + offset,
    pathKey: key,
    children,
  });
  // S(A(a, b), A(c(x)), d)
  return row(1, row(2, row(3), row(4)), row(5, row(6, row(7))), row(8));
};

// The same tree with a wrapper above S and a group around the second A,
// which have the keys 20 and 21.
const withWrappers = (offset: number) => {
  const row = (key: number, ...children: TreeRow[]): TreeRow => ({
    id: key + offset,
    pathKey: key,
    children,
  });
  return row(20, row(1, row(2, row(3), row(4)), row(21, row(5, row(6, row(7)))), row(8)));
};

// The keys of the rows of `after` that are opened for the rows of `before`
// with the keys `open`.
const reopened = (before: TreeRow, open: number[], after: TreeRow, offset: number) =>
  [...rowsToOpen(after, openRows(before, new Set(open)))].map((id) => id - offset).sort((a, b) => a - b);

describe("the open rows of a tree", () => {
  it("are opened in the tree of another parse, which has other ids", () => {
    expect(reopened(tree(0), [1, 5, 6], tree(100), 100)).toEqual([1, 5, 6]);
  });

  it("include a row under a closed row, which stays closed", () => {
    expect(reopened(tree(0), [6], tree(100), 100)).toEqual([6]);
  });

  it("do not include a row without children", () => {
    expect(reopened(tree(0), [3, 8], tree(100), 100)).toEqual([]);
  });

  it("are found under rows that the tree before did not show, which are opened", () => {
    expect(reopened(tree(0), [1, 5], withWrappers(100), 100)).toEqual([1, 5, 20, 21]);
    // S was closed and stays closed. The wrapper and the group are opened.
    expect(reopened(tree(0), [5], withWrappers(100), 100)).toEqual([5, 20, 21]);
  });

  it("are found again when those rows are not shown", () => {
    expect(reopened(withWrappers(0), [20, 1, 21, 5], tree(100), 100)).toEqual([1, 5]);
  });

  it("are not found in a tree that does not have their places", () => {
    const other: TreeRow = { id: 0, pathKey: 99, children: [{ id: 1, pathKey: 98, children: [] }] };
    expect(reopened(tree(0), [1, 5], other, 0)).toEqual([]);
  });
});
