#!/bin/bash
matrust report.m --svg report.svg > night.txt || echo "report failed" >> night.txt
matrust --max-steps 100000 -batch read_all >> night.txt || echo "logs failed" >> night.txt

