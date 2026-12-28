# frozen_string_literal: true

module OmniBuf
  class Error < StandardError; end

  class DecodeError < Error; end

  class EncodeError < Error; end

  # Configurable safety limits for decoding untrusted OmniBuf payloads.
  class DecodeOptions
    attr_reader :max_depth, :max_elements, :validate_utf8

    def initialize(
      max_depth: Wire::MAX_NESTING_DEPTH,
      max_elements: Wire::DEFAULT_MAX_ELEMENTS,
      validate_utf8: true
    )
      @max_depth = max_depth
      @max_elements = max_elements
      @validate_utf8 = validate_utf8
    end

    DEFAULT = nil
  end

  # Shared element budget across nested collections in a single decode call.
  class ElementBudget
    attr_reader :max_elements, :used

    def initialize(max_elements = Wire::DEFAULT_MAX_ELEMENTS)
      @max_elements = max_elements
      @used = 0
    end

    def consume(count, context = "collection")
      @used += count
      return unless @used > @max_elements

      raise DecodeError, "omnibuf: #{context} element count #{@used} exceeds max_elements #{@max_elements}"
    end
  end
end
