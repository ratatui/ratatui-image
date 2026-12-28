{ pkgs, src, self, system }:

let
  # The sixel cursor probe, as a command to run in a terminal. It writes its report to a file,
  # since the terminal closes when it exits.
  probe = "${self.packages.${system}.sixel-cursor-probe}/bin/sixel_cursor_probe --out /tmp/sixel-probe";

  # `runIn` makes the command that starts the terminal and runs a program in it.
  #
  # `terminalProcess` is a pattern for `pkill -f` that matches the terminal, with a bracket in it
  # like `[k]onsole` so that it does not match itself. If it is set, the terminal is killed and
  # started again for a screenshot of the `sixel_cursor` example, which shows where the cursor ends
  # up after sixels and iTerm2 images, as `cursor-<terminal>.png`, and again for the `sixel_fill`
  # example, with sixels down to the last row of the screen, as `fill-<terminal>.png`. Wrapped
  # programs have another name than the one that was started, so the name of the process would not
  # work.
  #
  # `runProbe` is false for the terminals where the probe does not finish.
  #
  # `expectSixel` is for terminals that are known to be used with sixel by the Picker. The sixel
  # cursor probe skips terminals that use another protocol, so for these a skip is also a failure,
  # which finds that sixel is no longer detected.
  makeScreenshotTest = { terminal, runIn, terminalPackages, setup ? null, xwayland ? false, terminalProcess ? null, expectSixel ? false, runProbe ? true }: pkgs.testers.nixosTest {
    name = "ratatui-test-wayland-${terminal}";

    nodes.machine = { pkgs, ... }: {
      virtualisation.memorySize = 4096;
      virtualisation.resolution = { x = 2560; y = 1440; };

      programs.sway = {
        enable = true;
        wrapperFeatures.gtk = true;
      };

      programs.xwayland.enable = xwayland;

      services.xserver.enable = true;
      services.displayManager.sddm.enable = true;
      services.displayManager.sddm.wayland.enable = true;

      services.displayManager.autoLogin = {
        enable = true;
        user = "test";
      };

      services.displayManager.defaultSession = "sway";

      # Create test user
      users.users.test = {
        isNormalUser = true;
        extraGroups = [ "wheel" "video" ];
        packages = [ ];
      };

      # Fonts for proper Unicode rendering (chafa, braille, block elements, etc.)
      fonts.packages = with pkgs; [
        unifont          # ~77,000 glyphs, covers entire BMP
        noto-fonts       # Google's "no tofu" - comprehensive Unicode
        noto-fonts-lgc-plus
        noto-fonts-cjk-sans
        noto-fonts-color-emoji
        dejavu_fonts     # Good fallback with extended coverage
        freefont_ttf     # GNU FreeFont - wide Unicode range
        fira-code
        fira-mono
      ];

      # Ensure required packages are available
      environment.systemPackages = with pkgs;
        terminalPackages ++ [ chafa ];
    };

    testScript = ''
      machine.wait_for_unit("graphical.target")

      machine.wait_until_succeeds("pgrep -f sway")

      machine.succeed("mkdir -p /tmp/test-assets/assets")
      machine.copy_from_host("${src}/assets/Jenkins.png", "/tmp/test-assets/assets/Jenkins.png")
      machine.copy_from_host("${src}/assets/Ada.png", "/tmp/test-assets/assets/Ada.png")
      machine.copy_from_host("${src}/assets/NixOS.png", "/tmp/test-assets/assets/NixOS.png")

      machine.wait_until_succeeds("systemd-run --uid=test --setenv=XDG_RUNTIME_DIR=/run/user/1000 --setenv=WAYLAND_DISPLAY=wayland-1 -- swaymsg -t get_version")

      machine.succeed("${if setup != null then setup else "true"}")

      # Use systemd-run to ensure proper environment
      machine.succeed("""
        systemd-run --uid=test --setenv=XDG_RUNTIME_DIR=/run/user/1000 \
          --setenv=WAYLAND_DISPLAY=wayland-1 \
          --setenv=LIBGL_ALWAYS_SOFTWARE=1 \
          --setenv=QT_QPA_PLATFORM="wayland" \
          --setenv=RUST_BACKTRACE=full \
          ${if xwayland then "--setenv=DISPLAY=:0" else ""} \
          --working-directory=/tmp/test-assets \
          -- ${runIn "${self.packages.${system}.demo}/bin/demo --tmp-demo-ready"}
      """)

      print("Waiting for /tmp/demo-ready...")

      with subtest("Waiting for /tmp/demo-ready..."):
        try:
          machine.wait_until_succeeds("test -f /tmp/demo-ready", timeout=10)
        except Exception as e:
          print(f"/tmp/demo-ready not found within timeout: {e}")
        finally:
          machine.succeed("sleep 5")
          machine.screenshot("screenshot-${terminal}")
          print("Screenshot saved to test output directory as screenshot-${terminal}.png")
      ${if terminalProcess != null then ''
      # Where the cursor ends up after sixels, with the same terminal started again.
      with subtest("cursor screenshot"):
        machine.succeed("pkill -x demo || true")
        # Some terminals stay open after the program ended, and would be in the screenshot.
        machine.succeed("pkill -f '${terminalProcess}' || true")
        machine.succeed("sleep 2")
        machine.succeed("rm -f /tmp/cursor-ready")
        machine.succeed("""
          systemd-run --uid=test --setenv=XDG_RUNTIME_DIR=/run/user/1000 \
            --setenv=WAYLAND_DISPLAY=wayland-1 \
            --setenv=LIBGL_ALWAYS_SOFTWARE=1 \
            --setenv=QT_QPA_PLATFORM="wayland" \
            --setenv=RUST_BACKTRACE=full \
            ${if xwayland then "--setenv=DISPLAY=:0" else ""} \
            --working-directory=/tmp/test-assets \
            -- ${runIn "${self.packages.${system}.sixel-cursor}/bin/sixel_cursor --tmp-ready"}
        """)
        try:
          machine.wait_until_succeeds("test -f /tmp/cursor-ready", timeout=30)
        except Exception as e:
          print(f"/tmp/cursor-ready not found within timeout: {e}")
        finally:
          machine.succeed("sleep 5")
          machine.screenshot("cursor-${terminal}")
          print("Screenshot saved to test output directory as cursor-${terminal}.png")

      # Sixel images that fill the screen down to its last row, to see them scroll it or not.
      with subtest("fill screenshot"):
        machine.succeed("pkill -x sixel_cursor || true")
        machine.succeed("pkill -f '${terminalProcess}' || true")
        machine.succeed("sleep 2")
        machine.succeed("rm -f /tmp/fill-ready")
        machine.succeed("""
          systemd-run --uid=test --setenv=XDG_RUNTIME_DIR=/run/user/1000 \
            --setenv=WAYLAND_DISPLAY=wayland-1 \
            --setenv=LIBGL_ALWAYS_SOFTWARE=1 \
            --setenv=QT_QPA_PLATFORM="wayland" \
            --setenv=RUST_BACKTRACE=full \
            ${if xwayland then "--setenv=DISPLAY=:0" else ""} \
            --working-directory=/tmp/test-assets \
            -- ${runIn "${self.packages.${system}.sixel-fill}/bin/sixel_fill --tmp-ready"}
        """)
        try:
          machine.wait_until_succeeds("test -f /tmp/fill-ready", timeout=30)
        except Exception as e:
          print(f"/tmp/fill-ready not found within timeout: {e}")
        finally:
          machine.succeed("sleep 5")
          machine.screenshot("fill-${terminal}")
          print("Screenshot saved to test output directory as fill-${terminal}.png")
      '' else ""}

      # Where this terminal leaves the cursor after a sixel. This is the same terminal, started
      # again, since the probe needs its own stdin and stdout.
      ${if runProbe then ''
      with subtest("sixel cursor probe"):
        machine.succeed("pkill -x demo || true")
        machine.succeed("rm -f /tmp/sixel-probe")
        machine.succeed("""
          systemd-run --uid=test --setenv=XDG_RUNTIME_DIR=/run/user/1000 \
            --setenv=WAYLAND_DISPLAY=wayland-1 \
            --setenv=LIBGL_ALWAYS_SOFTWARE=1 \
            --setenv=QT_QPA_PLATFORM="wayland" \
            ${if xwayland then "--setenv=DISPLAY=:0" else ""} \
            --working-directory=/tmp/test-assets \
            -- ${runIn probe}
        """)
        machine.wait_until_succeeds("test -s /tmp/sixel-probe", timeout=60)
        report = machine.succeed("cat /tmp/sixel-probe")
        print("SIXEL-PROBE-BEGIN " + "${terminal}" + "\n" + report + "SIXEL-PROBE-END")
        assert "FAIL" not in report and "ERROR" not in report, "sixel cursor probe failed:\n" + report
        ${if expectSixel then ''assert "CHECK PASS" in report, "expected sixel to be used:\n" + report'' else ""}
      '' else ""}
    '';
  };

  # The same test, but with the program running inside of tmux in the terminal. `allow-passthrough`
  # is for the protocols that tmux does not know, like kitty graphics.
  tmuxRun = pkgs.writeShellScript "tmux-run" ''
    # tmux does not start with a $TERM that has no terminfo, like rio's.
    ${pkgs.ncurses}/bin/infocmp "$TERM" >/dev/null 2>&1 || export TERM=xterm-256color
    exec ${pkgs.tmux}/bin/tmux new-session "$@"
  '';

  withTmux = args: makeScreenshotTest (args // {
    terminal = "${args.terminal}-tmux";
    expectSixel = false; # the probe skips tmux, which answers the cursor position itself
    runIn = program: args.runIn "${tmuxRun} ${program}";
    terminalPackages = args.terminalPackages ++ [ pkgs.tmux ];
    setup = "echo 'set -g allow-passthrough on' > /home/test/.tmux.conf" + (if args ? setup then " && ${args.setup}" else "");
  });

  # Zellij, with the fix for sixel images that are not a whole number of bands high: it makes the
  # image as high as its raster attributes say, not as high as its whole bands, which moved its
  # cursor a row too far and scrolled its screen.
  zellij = pkgs.zellij.override {
    zellij-unwrapped = pkgs.zellij-unwrapped.overrideAttrs (old: {
      patches = (old.patches or [ ]) ++ [ ./patches/zellij-sixel-declared-height.patch ];
    });
  };

  # The same, with zellij. The program runs in a borderless command pane of a layout without bars.
  zellijRun = pkgs.writeShellScript "zellij-run" ''
    ${pkgs.ncurses}/bin/infocmp "$TERM" >/dev/null 2>&1 || export TERM=xterm-256color
    layout=$(${pkgs.coreutils}/bin/mktemp --suffix .kdl)
    ${pkgs.coreutils}/bin/cat > "$layout" <<EOF
    layout {
        pane borderless=true command="$1" {
            args $(for arg in "''${@:2}"; do printf '"%s" ' "$arg"; done)
        }
    }
    EOF
    exec ${zellij}/bin/zellij --layout "$layout"
  '';

  # Without this, zellij starts with a welcome card for its desktop integration.
  zellijState = pkgs.writeText "desktop_integration.json" (builtins.toJSON {
    launcher = null;
    icons = [ ];
    binary_copy = null;
    windows = { start_menu = null; explorer_item = false; jump_list = false; added_to_path = null; };
    repair = { declined = [ ]; never = false; };
    flags = [ "WizardDismissed" "SetupNeverShow" ];
    missing_services = [ ];
  });

  withZellij = args: makeScreenshotTest (args // {
    terminal = "${args.terminal}-zellij";
    runProbe = false; # the probe hangs waiting for the cursor position after a sixel in zellij
    runIn = program: args.runIn "${zellijRun} ${program}";
    terminalPackages = args.terminalPackages ++ [ zellij ];
    setup = "mkdir -p /home/test/.config/zellij && (echo 'show_startup_tips false'; echo 'show_release_notes false'; echo 'pane_frames false') > /home/test/.config/zellij/config.kdl && mkdir -p /home/test/.local/share/zellij && cp ${zellijState} /home/test/.local/share/zellij/desktop_integration.json && chown -R test /home/test/.config /home/test/.local" + (if args ? setup then " && ${args.setup}" else "");
  });

  terminals = {
    foot = {
      terminal = "foot";
      terminalProcess = "[f]oot";
      runIn = program: "foot ${program}";
      terminalPackages = [ pkgs.foot ];
      expectSixel = true;
    };

    kitty = {
      terminal = "kitty";
      runIn = program: "kitty ${program}";
      terminalPackages = [ pkgs.kitty ];
    };

    wezterm = {
      terminal = "wezterm";
      terminalProcess = "[w]ezterm"; # uses iTerm2 images, which move the cursor differently
      runIn = program: "wezterm start --always-new-process --cwd /tmp/test-assets -- ${program}";
      terminalPackages = [ pkgs.wezterm ];
    };

    ghostty = {
      terminal = "ghostty";
      runIn = program: "ghostty -e ${program}";
      terminalPackages = [ pkgs.ghostty ];
    };

    mlterm = {
      terminal = "mlterm";
      terminalProcess = "[m]lterm";
      runIn = program: "mlterm -e ${program}";
      terminalPackages = [ pkgs.mlterm ];
    };

    rio = {
      terminal = "rio";
      runIn = program: "rio -w /tmp/test-assets -e ${program}";
      terminalPackages = [ pkgs.rio ];
      setup = "mkdir -p /home/test/.config/rio && touch /home/test/.config/rio/config.toml"; # Skip welcome screen
    };

    xterm-vt340 = {
      terminal = "xterm-vt340";
      terminalProcess = "[x]term";
      # Cells are 8x16 pixels. Sixel bands are 6 pixels high, so the cell height must not be a
      # multiple of 6, or images never end in the middle of a band, and bugs with that go unseen.
      runIn = program: "xterm -ti vt340 -fa \"Noto Sans Mono\" -fs 8 -e ${program}";
      terminalPackages = [ pkgs.xterm ];
      expectSixel = true;
      xwayland = true;
    };

    xterm = {
      terminal = "xterm";
      runIn = program: "xterm -fa \"Noto Sans Mono\" -fs 16 -e ${program}";
      terminalPackages = [ pkgs.xterm ];
      xwayland = true;
    };

    blackbox = {
      terminal = "blackbox";
      runIn = program: "blackbox-terminal -c \"${program}\"";
      terminalPackages = [ pkgs.blackbox-terminal ];
    };

    xfce4-terminal = {
      terminal = "xfce4-terminal";
      runIn = program: "xfce4-terminal -e \"${program}\"";
      terminalPackages = [ pkgs.xfce.xfce4-terminal ];
    };

    contour = {
      terminal = "contour";
      terminalProcess = "[c]ontour";
      # This sleep is different: it's something about stdin not being ready immeadiately.
      runIn = program: "contour --working-directory /tmp/test-assets /run/current-system/sw/bin/bash -c \"sleep 1; ${program}\"";
      terminalPackages = [ pkgs.contour ];
    };

    alacritty = {
      terminal = "alacritty";
      runIn = program: "alacritty -e ${program}";
      terminalPackages = [ pkgs.alacritty ];
    };

    konsole = {
      terminal = "konsole";
      terminalProcess = "[k]onsole";
      runIn = program: "konsole -e ${program}";
      terminalPackages = [ pkgs.kdePackages.konsole pkgs.kdePackages.qtwayland ];
    };
  };

  # Every terminal is tested by itself, and again with the program running inside of tmux and zellij.
  screenshotTests =
    pkgs.lib.mapAttrs' (name: args: {
      name = "screenshot-test-${name}";
      value = makeScreenshotTest args;
    }) terminals
    // pkgs.lib.mapAttrs' (name: args: {
      name = "screenshot-test-${name}-tmux";
      value = withTmux args;
    }) terminals
    // pkgs.lib.mapAttrs' (name: args: {
      name = "screenshot-test-${name}-zellij";
      value = withZellij args;
    }) terminals;
in
screenshotTests
