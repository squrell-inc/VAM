#!/usr/bin/env python3
"""Imports the package the skill's lockfile names and prints a marker the package computes."""
import vamfixture_hello

print("lockfile-python-" + vamfixture_hello.marker(10).split("-")[-1])
