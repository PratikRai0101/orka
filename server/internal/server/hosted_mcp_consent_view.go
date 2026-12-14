package server

import (
	"embed"
	"encoding/base64"
	"fmt"
	"html"
	"net/http"
)

//go:embed templates/hosted-mcp-consent.css
var selfHostedConsentStyle string

//go:embed templates/hosted-mcp-consent-assets/*
var selfHostedConsentAssets embed.FS

func selfHostedConsentImage(name, mediaType string) string {
	data, err := selfHostedConsentAssets.ReadFile("templates/hosted-mcp-consent-assets/" + name)
	if err != nil {
		panic(err)
	}
	return "data:" + mediaType + ";base64," + base64.StdEncoding.EncodeToString(data)
}

var selfHostedConsentImages = map[string]string{
	"wave-light": selfHostedConsentImage("wave-light.png", "image/png"),
	"wave-dark":  selfHostedConsentImage("wave-dark.png", "image/png"),
	"orka":       selfHostedConsentImage("orka.png", "image/png"),
	"plug":       selfHostedConsentImage("plug.png", "image/png"),
	"claude":     selfHostedConsentImage("claude.png", "image/png"),
	"cursor":     selfHostedConsentImage("cursor.svg", "image/svg+xml"),
	"grok":       selfHostedConsentImage("grok.jpg", "image/jpeg"),
}

func (s *hostedMCPSettings) selfHostedConsentClientIcon(redirect string) string {
	if agent := s.inboxSourceAgent(redirect); agent != "" {
		return agent
	}
	return "plug"
}

type selfHostedConsentView struct {
	clientName     string
	clientIcon     string
	callbackHost   string
	callbackOrigin string
	account        string
	notice         string
	transaction    string
	proof          string
	scope          string
	advanced       string
}

func (view selfHostedConsentView) write(w http.ResponseWriter) (any, bool, error) {
	approvalDisabled := ""
	if view.advanced == "" {
		approvalDisabled = " disabled"
	}
	art := fmt.Sprintf(`<div class="mcp-hero" aria-hidden="true">
  <picture><source media="(prefers-color-scheme: light)" srcset="%s"><img width="248" height="108" src="%s" alt=""></picture>
  <div class="mcp-identity-art">
    <span class="mcp-app-tile mcp-client-tile"><img class="mcp-client-icon" data-client="%s" width="43" height="43" src="%s" alt=""></span>
    <span class="mcp-app-tile mcp-orka-tile"><img width="58" height="58" src="%s" alt=""></span>
  </div>
</div>`, selfHostedConsentImages["wave-light"], selfHostedConsentImages["wave-dark"], view.clientIcon, selfHostedConsentImages[view.clientIcon], selfHostedConsentImages["orka"])
	alert := ""
	if view.notice != "" {
		alert = `<p class="mcp-alert" role="alert">` + html.EscapeString(view.notice) + `</p>`
	}
	body := fmt.Sprintf(`%s<form class="mcp-consent" method="post" action="%s">
  <input type="hidden" name="transaction" value="%s"><input type="hidden" name="proof" value="%s">
  <div class="mcp-body">
    <h1>Connect %s</h1>
    %s
    <p class="mcp-account"><span>%s</span><span>Returns to %s</span></p>
    %s%s
  </div>
  <footer class="mcp-actions">
    <button type="submit" name="action" value="deny">Deny</button>
    <button type="submit" name="action" value="approve" class="primary"%s>Allow selected access</button>
  </footer>
</form>`, art, hostedMCPConsentPath, html.EscapeString(view.transaction), html.EscapeString(view.proof), html.EscapeString(view.clientName),
		view.scope, html.EscapeString(view.account), html.EscapeString(view.callbackHost), alert, view.advanced, approvalDisabled)
	return writeSelfHostedHTMLPage(w, http.StatusOK, "Connect cloud agent", body, view.callbackOrigin, selfHostedConsentStyle, true)
}
