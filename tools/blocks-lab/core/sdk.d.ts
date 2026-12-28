/** What a file in `logic/` can use. There is nothing else: no files, no network, no clock but `today`. */
type Row = Record<string, string | number | null>;
type Values = Record<string, string | number | null>;
declare const app: {
  /** All rows of a question. Values go in by name: `where stage = :stage`. */
  all(sql: string, values?: Values): Row[];
  /** The first row, or null. */
  one(sql: string, values?: Values): Row | null;
  /** Changes data. All changes of one press happen, or none does. Gives the id of the last new row. */
  run(sql: string, values?: Values): number;
  /** Ends the press, undoes its changes and shows the message to the person or the agent. */
  stop(message: string): never;
  /** Opens a screen after the press. */
  go(screen: string, values?: Values): void;
  /** Who pressed, or "screen" while a `:read` function works out data. */
  by: "person" | "agent" | "screen";
  /** Today as `2026-12-28`. */
  today: string;
};
