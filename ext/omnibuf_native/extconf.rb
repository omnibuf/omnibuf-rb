# frozen_string_literal: true

require "rbconfig"

def find_cargo
  ENV.fetch("PATH", "").split(File::PATH_SEPARATOR).each do |dir|
    candidate = File.join(dir, "cargo")
    return candidate if File.executable?(candidate) && !File.directory?(candidate)
  end
  nil
end

dlext = RbConfig::CONFIG["DLEXT"] || "so"
ruby_bin = RbConfig.ruby
cargo = find_cargo

makefile = if cargo
             <<~MAKEFILE
               RUBY = #{ruby_bin}
               CARGO = #{cargo}
               DLEXT = #{dlext}
               RUBYARCHDIR ?= $(sitearchdir)
               TARGET_NAME = omnibuf_native.$(DLEXT)

               .PHONY: all install clean distclean

               all: $(TARGET_NAME)

               $(TARGET_NAME):
               \tRUBY="$(RUBY)" "$(CARGO)" build --release
               \tif [ -f target/release/libomnibuf_native.dylib ]; then \\
               \t\tcp target/release/libomnibuf_native.dylib "$(TARGET_NAME)"; \\
               \telse \\
               \t\tcp target/release/libomnibuf_native.so "$(TARGET_NAME)"; \\
               \tfi

               install: all
               \tmkdir -p "$(DESTDIR)$(RUBYARCHDIR)/omnibuf"
               \tcp "$(TARGET_NAME)" "$(DESTDIR)$(RUBYARCHDIR)/omnibuf/$(TARGET_NAME)"

               clean:
               \trm -f "$(TARGET_NAME)"
               \t"$(CARGO)" clean || true

               distclean: clean
               \trm -f Makefile
             MAKEFILE
           else
             warn "omnibuf: cargo not found on PATH; skipping native Rust extension build (using pure Ruby fallback)"
             <<~MAKEFILE
               .PHONY: all install clean distclean

               all:
               \t@true

               install:
               \t@true

               clean:
               \t@true

               distclean:
               \trm -f Makefile
             MAKEFILE
           end

File.write("Makefile", makefile)
