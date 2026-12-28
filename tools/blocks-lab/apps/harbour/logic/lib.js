// Helpers for all logic files.
const sum = (rows, key) => rows.reduce((total, row) => total + row[key], 0);
const euro = (n) => "€" + Math.round(n).toString().replace(/\B(?=(\d{3})+$)/g, ",");
