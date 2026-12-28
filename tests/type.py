#!/usr/bin/env python3
"""Runs a command at a terminal of its own, waits until it asks something, and types the answer:

    type.py <the end of the question> <answer> <command> [<argument>...]
"""
import os, pty, sys

question, answer, *command = sys.argv[1:]
child, terminal = pty.fork()
if child == 0:
    os.execvp(command[0], command)
said = b""
asked = False
try:
    while new := os.read(terminal, 4096):
        os.write(1, new)
        said += new
        if not asked and question.encode() in said:
            asked = True
            os.write(terminal, answer.encode() + b"\n")
except OSError:
    # It has ended.
    pass
code = os.waitstatus_to_exitcode(os.waitpid(child, 0)[1])
sys.exit(code if asked else f"it did not ask: {question}")
