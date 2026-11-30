// Imports the package the skill's lockfile names and prints a marker the package computes.
const { marker } = require("vamfixture-hello");

console.log("lockfile-js-" + marker(10).split("-").pop());
