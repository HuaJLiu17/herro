"""Bounded active-app classification. No browser connection or network request."""
import re
from urllib.parse import urlsplit

SITES = {
    'gmail': ('mail.google.com', 'gmail'), 'outlook': ('outlook.live.com', 'outlook.office.com', 'outlook'),
    'slack': ('slack.com', 'slack'), 'teams': ('teams.microsoft.com', 'teams'),
    'whatsapp': ('web.whatsapp.com', 'whatsapp'), 'discord': ('discord.com', 'discord'),
    'google_docs': ('docs.google.com/document', 'google docs'), 'notion': ('notion.so', 'notion'),
    'chatgpt': ('chatgpt.com', 'chatgpt'), 'github': ('github.com', 'github'),
}


def classify(app, title='', address=''):
    site = ''
    if address:
        parsed = urlsplit(address if '://' in address else 'https://' + address)
        host = (parsed.hostname or '').casefold()
        for key, cues in SITES.items():
            for cue in cues:
                if '.' not in cue:
                    continue
                domain, _, path = cue.partition('/')
                if (host == domain or host.endswith('.' + domain)) and (not path or parsed.path.startswith('/' + path)):
                    site = key
                    break
            if site:
                break
    else:
        site = next((key for key, cues in SITES.items() if any(cue in title.casefold() for cue in cues)), '')
    process = app.casefold()
    if site in {'gmail', 'outlook'} or process in {'outlook', 'olk', 'thunderbird'}:
        category = 'email'
    elif site in {'slack', 'teams'} or process in {'slack', 'ms-teams', 'teams'}:
        category = 'work_chat'
    elif site in {'discord', 'whatsapp'} or process in {'discord', 'whatsapp', 'telegram'}:
        category = 'personal_chat'
    elif site in {'google_docs', 'notion'} or process in {'winword', 'notepad', 'code', 'cursor'}:
        category = 'document'
    else:
        category = 'other'
    return site, category


def vocabulary_scope(context):
    return context.site or context.app.casefold() or 'unknown_app'
