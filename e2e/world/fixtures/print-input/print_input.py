# Prints the tool's arguments exactly as they arrived on stdin (test nodes only).
import sys

sys.stdout.write("input: " + sys.stdin.read())
