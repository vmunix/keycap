// Keycap's private service uses the upstream login engine and chat server.
package main

import (
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"sort"
	"strings"
	"sync"

	"github.com/keybase/client/go/chat/storage"
	"github.com/keybase/client/go/chat/types"
	"github.com/keybase/client/go/client"
	"github.com/keybase/client/go/engine"
	"github.com/keybase/client/go/externals"
	"github.com/keybase/client/go/libkb"
	"github.com/keybase/client/go/protocol/keybase1"
	"github.com/keybase/client/go/service"
	"github.com/keybase/client/go/uidmap"
	"github.com/kyokomi/emoji/v2"
)

// Use a separate file store on both platforms. Keybase's OS keychain name
// is shared across production homes.
type config struct{ libkb.NullConfiguration }

func (config) GetHome() string                    { return os.Getenv("HOME") }
func (config) GetForceLinuxKeyring() (bool, bool) { return false, true }

func run(mode, socket string) (err error) {
	// ForceSecretStoreFile reads the environment, not the command configuration.
	if err := os.Setenv("KEYBASE_SECRET_STORE_FILE", "1"); err != nil {
		return err
	}
	g := externals.NewGlobalContextInit()
	defer func() { err = errors.Join(err, g.Shutdown(libkb.NewMetaContextBackground(g))) }()
	if mode == "login" {
		client.InitUI(g)
	}
	if err := g.Configure(config{}, libkb.ServiceUsage); err != nil {
		return err
	}
	if !g.Env.ForceSecretStoreFile() || g.Env.GetForceLinuxKeyring() {
		return errors.New("Keycap requires its own secret store")
	}
	g.SetUIDMapper(uidmap.NewUIDMap(g.Env.GetUIDMapFullNameCacheSize()))
	g.SetServiceSummaryMapper(uidmap.NewServiceSummaryMap(1000))
	svc := service.NewService(g, false)
	if err := svc.GetExclusiveLock(); err != nil {
		return err
	}
	g.SetService()
	router := service.NewUIRouter(g)
	g.SetUIRouter(router)
	if err := svc.SetupCriticalSubServices(); err != nil {
		return err
	}
	svc.SetupChatModules(nil)
	// The upstream sender otherwise fetches link previews after posting text.
	svc.ChatG().Unfurler = types.DummyUnfurler{}

	// Watch the private control socket from startup so parent exit during
	// background login/sync still releases the profile lock promptly.
	var (
		mu       sync.Mutex
		listener net.Listener
		eof      bool
	)
	if mode != "login" {
		go func() {
			_, _ = io.Copy(io.Discard, os.Stdin)
			mu.Lock()
			eof = true
			l := listener
			mu.Unlock()
			if l != nil {
				l.Close()
				return
			}
			_ = g.Shutdown(libkb.NewMetaContextBackground(g))
			os.Exit(1)
		}()
	}

	if mode != "check" {
		if mode == "serve" && !g.Env.GetConfig().GetUID().Exists() {
			return errors.New("run keycap --login to provision this profile first")
		}
		svc.RunBackgroundOperations(router)
		if mode == "login" {
			ui := g.UI
			m := libkb.NewMetaContextBackground(g).WithUIs(libkb.UIs{
				LoginUI: ui.GetLoginUI(), SecretUI: ui.GetSecretUI(),
				LogUI: ui.GetLogUI(), GPGUI: ui.GetGPGUI(),
				ProvisionUI: ui.GetProvisionUI(libkb.KexRoleProvisionee),
			})
			if err := engine.RunEngine2(m, engine.NewLogin(g, keybase1.DeviceTypeV2_DESKTOP, "", keybase1.ClientType_CLI)); err != nil {
				return err
			}
			// The login engine can finish an account recovery step without provisioning.
			if !g.ActiveDevice.Valid() {
				return errors.New("login finished without an active device")
			}
			return nil
		}
		if !g.ActiveDevice.Valid() {
			return errors.New("device locked, run keycap --login")
		}
	}

	l, err := net.Listen("unix", socket)
	if err != nil {
		return err
	}
	defer l.Close()
	mu.Lock()
	if eof {
		mu.Unlock()
		return nil
	}
	listener = l
	mu.Unlock()
	// stdin is the private control socket. Report readiness after setup.
	if _, err := os.Stdin.Write([]byte{1}); err != nil {
		return err
	}
	return svc.ListenLoop(l)
}

// Cargo embeds the service's supported shortcodes, glyphs and search aliases.
// This build step needs no profile or connection.
func writeEmojiCatalog() {
	var rows []string
	for code, glyph := range emoji.CodeMap() {
		if storage.EmojiExists(code) && storage.NormalizeShortCode(code) == code {
			rows = append(rows, code+"\t"+glyph+"\t"+strings.Join(emoji.AliasList(code), " "))
		}
	}
	sort.Strings(rows)
	fmt.Println(strings.Join(rows, "\n"))
}

func main() {
	if len(os.Args) == 2 && os.Args[1] == "emoji-catalog" {
		writeEmojiCatalog()
		return
	}

	if len(os.Args) != 3 || (os.Args[1] != "check" && os.Args[1] != "serve" && os.Args[1] != "login") {
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2]); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
