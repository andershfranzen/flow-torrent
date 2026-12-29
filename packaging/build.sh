#!/usr/bin/env bash
set -euo pipefail
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p dist
if [[ $1 == windows ]]; then
    export CMAKE_GENERATOR=Ninja
fi
cargo build --locked --release
bin=target/release/flow
if [[ $1 == windows ]]; then bin+=.exe; fi
"$bin" --version
"$bin" create LICENSE test.torrent
test -s test.torrent
case "$1" in
linux)
    make test gui-test
    pkg=flow-torrent
    mkdir -p pkg/DEBIAN
    make install DESTDIR="$PWD/pkg" PREFIX=/usr
    # The target system maintains this cache for all installed applications.
    rm -f pkg/usr/share/applications/mimeinfo.cache
    install -Dm644 LICENSE pkg/usr/share/doc/$pkg/copyright
    install -Dm644 vendor/librqbit/LICENSE pkg/usr/share/doc/$pkg/librqbit-LICENSE
    cat > pkg/DEBIAN/control <<CONTROL
Package: $pkg
Version: $version-1
Architecture: amd64
Maintainer: Flow contributors <140062222+andershfranzen@users.noreply.github.com>
Depends: libgtk-4-1 (>= 4.12), librsvg2-common, libssl3t64, ca-certificates, libc6 (>= 2.39), libgcc-s1, adwaita-icon-theme
Description: Native GTK4 BitTorrent client
CONTROL
    dpkg-deb --root-owner-group --build pkg "dist/flow-torrent_${version}-1_amd64.deb"
    ;;
windows)
    mkdir Flow
    cp "$bin" Flow/Flow.exe
    ldd "$bin" | awk '/=> \/ucrt64\/bin\// {print $3}' | sort -u | xargs -r -I '{}' cp '{}' Flow/
    mkdir -p Flow/share/icons Flow/share/glib-2.0
    cp -r /ucrt64/share/icons/{Adwaita,hicolor} Flow/share/icons/
    cp -r /ucrt64/share/glib-2.0/schemas Flow/share/glib-2.0/
    cp LICENSE Flow/
    cp vendor/librqbit/LICENSE Flow/librqbit-LICENSE
    (cd Flow && PATH=/usr/bin:/c/Windows/System32 ./Flow.exe create LICENSE packaged.torrent && test -s packaged.torrent && rm packaged.torrent)
    zip -qr "dist/Flow-$version-windows-x64.zip" Flow
    ;;
macos)
    app=Flow.app/Contents
    mkdir -p "$app"/{MacOS,Frameworks,Resources/share/{icons,glib-2.0}}
    mkdir -p "$app/Resources/gio-modules" Flow.iconset
    for size in 16 32 128 256 512; do
        rsvg-convert -w "$size" -h "$size" share/flow.svg > "Flow.iconset/icon_${size}x${size}.png"
        rsvg-convert -w "$((size*2))" -h "$((size*2))" share/flow.svg > "Flow.iconset/icon_${size}x${size}@2x.png"
    done
    iconutil -c icns Flow.iconset -o "$app/Resources/Flow.icns"
    cp "$bin" "$app/MacOS/flow"
    cp packaging/Info.plist "$app/"
    plutil -replace CFBundleShortVersionString -string "$version" "$app/Info.plist"
    plutil -replace CFBundleVersion -string "$version" "$app/Info.plist"
    cp packaging/launch "$app/MacOS/FlowLauncher"
    chmod +x "$app/MacOS/FlowLauncher"
    cp LICENSE "$app/Resources/"
    cp vendor/librqbit/LICENSE "$app/Resources/librqbit-LICENSE"
    cp -RL "$(brew --prefix)/share/icons/Adwaita" "$app/Resources/share/icons/"
    cp -RL "$(brew --prefix)/share/glib-2.0/schemas" "$app/Resources/share/glib-2.0/"
    glib-compile-schemas "$app/Resources/share/glib-2.0/schemas"
    dylibbundler -b -x "$app/MacOS/flow" -d "$app/Frameworks/" -p @executable_path/../Frameworks/
    for file in "$app"/Frameworks/*.dylib; do codesign --force -s - "$file"; done
    codesign --force -s - "$app/MacOS/flow"
    codesign --force -s - Flow.app
    codesign --verify --deep --strict Flow.app
    "$app/MacOS/FlowLauncher" create LICENSE packaged.torrent
    test -s packaged.torrent
    # Exercise the actual launcher and check that all non-system libraries travel with it.
    DYLD_PRINT_LIBRARIES=1 "$app/MacOS/FlowLauncher" --version 2>loaded.log
    if grep -E '/(opt/homebrew|usr/local/Cellar)/.*dylib' loaded.log; then exit 1; fi
    "$app/MacOS/FlowLauncher" >startup.log 2>&1 &
    pid=$!
    sleep 6
    cat startup.log
    if grep -E 'CRITICAL|implemented in both' startup.log; then exit 1; fi
    kill -0 "$pid"
    kill "$pid"
    wait "$pid" || true
    ditto -c -k --keepParent Flow.app "dist/Flow-$version-macos-arm64.zip"
    ;;
esac
