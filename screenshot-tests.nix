{ pkgs, src, self, system }:

let
  # `runIn` makes the command that starts the terminal and runs a program in it.
  #
  # `terminalProcess` is a pattern for `pkill -f` that matches the terminal, with a bracket in it
  # like `[k]onsole` so that it does not match itself. If it is set, the terminal is killed and
  # started again for a screenshot of the `sixel_cursor` example, which shows where the cursor ends
  # up after sixels, as `cursor-<terminal>.png`. Wrapped programs have another name than the one that
  # was started, so the name of the process would not work.
  makeScreenshotTest = { terminal, runIn, terminalPackages, setup ? null, xwayland ? false, terminalProcess ? null }: pkgs.testers.nixosTest {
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
      with subtest("sixel cursor screenshot"):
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
      '' else ""}
    '';
  };

  screenshotTests = {
    screenshot-test-foot = makeScreenshotTest {
      terminal = "foot";
      terminalProcess = "[f]oot";
      runIn = program: "foot ${program}";
      terminalPackages = [ pkgs.foot ];
    };

    screenshot-test-kitty = makeScreenshotTest {
      terminal = "kitty";
      runIn = program: "kitty ${program}";
      terminalPackages = [ pkgs.kitty ];
    };

    screenshot-test-wezterm = makeScreenshotTest {
      terminal = "wezterm";
      runIn = program: "wezterm start --always-new-process --cwd /tmp/test-assets -- ${program}";
      terminalPackages = [ pkgs.wezterm ];
    };

    screenshot-test-ghostty = makeScreenshotTest {
      terminal = "ghostty";
      runIn = program: "ghostty -e ${program}";
      terminalPackages = [ pkgs.ghostty ];
    };

    screenshot-test-mlterm = makeScreenshotTest {
      terminal = "mlterm";
      terminalProcess = "[m]lterm";
      runIn = program: "mlterm -e ${program}";
      terminalPackages = [ pkgs.mlterm ];
    };

    screenshot-test-rio = makeScreenshotTest {
      terminal = "rio";
      runIn = program: "rio -w /tmp/test-assets -e ${program}";
      terminalPackages = [ pkgs.rio ];
      setup = "mkdir -p /home/test/.config/rio && touch /home/test/.config/rio/config.toml"; # Skip welcome screen
    };

    screenshot-test-xterm-vt340 = makeScreenshotTest {
      terminal = "xterm-vt340";
      terminalProcess = "[x]term";
      runIn = program: "xterm -ti vt340 -fa \"Noto Sans Mono\" -fs 16 -e ${program}";
      terminalPackages = [ pkgs.xterm ];
      xwayland = true;
    };

    screenshot-test-xterm = makeScreenshotTest {
      terminal = "xterm";
      runIn = program: "xterm -fa \"Noto Sans Mono\" -fs 16 -e ${program}";
      terminalPackages = [ pkgs.xterm ];
      xwayland = true;
    };

    screenshot-test-blackbox = makeScreenshotTest {
      terminal = "blackbox";
      runIn = program: "blackbox-terminal -c \"${program}\"";
      terminalPackages = [ pkgs.blackbox-terminal ];
    };

    screenshot-test-xfce4-terminal = makeScreenshotTest {
      terminal = "xfce4-terminal";
      runIn = program: "xfce4-terminal -e \"${program}\"";
      terminalPackages = [ pkgs.xfce.xfce4-terminal ];
    };

    screenshot-test-contour = makeScreenshotTest {
      terminal = "contour";
      terminalProcess = "[c]ontour";
      # This sleep is different: it's something about stdin not being ready immeadiately.
      runIn = program: "contour --working-directory /tmp/test-assets /run/current-system/sw/bin/bash -c \"sleep 1; ${program}\"";
      terminalPackages = [ pkgs.contour ];
    };

    screenshot-test-alacritty = makeScreenshotTest {
      terminal = "alacritty";
      runIn = program: "alacritty -e ${program}";
      terminalPackages = [ pkgs.alacritty ];
    };

    screenshot-test-konsole = makeScreenshotTest {
      terminal = "konsole";
      terminalProcess = "[k]onsole";
      runIn = program: "konsole -e ${program}";
      terminalPackages = [ pkgs.kdePackages.konsole pkgs.kdePackages.qtwayland ];
    };
  };
in
screenshotTests
