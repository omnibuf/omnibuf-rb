# frozen_string_literal: true

$LOAD_PATH.unshift(File.expand_path("../lib", __dir__))
$LOAD_PATH.unshift(File.expand_path("../gen", __dir__))

require "minitest/autorun"
require "omnibuf"
require_relative "support/conformance_models"
