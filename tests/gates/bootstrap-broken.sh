#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

engine=$1
plan_file=$2
shift 2
exec "$engine" --plan-file "$plan_file" $*
