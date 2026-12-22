// The approved design of Renovo, exactly as Chroma exported it (chroma-project.json).
// A module rather than JSON, because the app's content policy allows no fetch.
export default {
  "version": 1,
  "theme": "monochrome",
  "mode": "dark",
  "style": "clear",
  "variant": "standard",
  "fontProfile": "plex",
  "shape": "balanced",
  "density": "standard",
  "designTokens": {
    "version": "1.0.0",
    "units": {
      "layout": "logical",
      "type": "scalable",
      "time": "ms",
      "contrast": "ratio"
    },
    "space": [
      0,
      4,
      8,
      12,
      16,
      20,
      24,
      28,
      32,
      40,
      48,
      64
    ],
    "type": {
      "caption": {
        "size": 12,
        "line": 18,
        "weight": 400
      },
      "label": {
        "size": 14,
        "line": 20,
        "weight": 600
      },
      "body": {
        "size": 14,
        "line": 22,
        "weight": 400
      },
      "reading": {
        "size": 16,
        "line": 24,
        "weight": 400
      },
      "section": {
        "size": 20,
        "line": 28,
        "weight": 600
      },
      "title": {
        "size": 28,
        "line": 36,
        "weight": 700
      },
      "code": {
        "size": 14,
        "line": 22,
        "weight": 400
      }
    },
    "input": {
      "pointer": {
        "target": 32,
        "row": 36,
        "body": 14,
        "icon": 20,
        "ring": 2,
        "offset": 2
      },
      "touch": {
        "target": 48,
        "row": 48,
        "body": 16,
        "icon": 24,
        "ring": 2,
        "offset": 2
      },
      "tv": {
        "target": 64,
        "row": 96,
        "body": 22,
        "icon": 32,
        "ring": 3,
        "offset": 4
      }
    },
    "icon": {
      "grid": 24,
      "stroke": 2,
      "cap": "round",
      "join": "round"
    },
    "elevation": {
      "canvas": {
        "y": 0,
        "blur": 0,
        "alpha": 0
      },
      "panel": {
        "y": 0,
        "blur": 0,
        "alpha": 0
      },
      "floating": {
        "y": 4,
        "blur": 16,
        "alpha": 0.12
      },
      "dialog": {
        "y": 12,
        "blur": 32,
        "alpha": 0.18
      }
    },
    "motion": {
      "full": {
        "feedback": 120,
        "panel": 180,
        "dialog": 240
      },
      "reduced": {
        "feedback": 80,
        "panel": 0,
        "dialog": 0
      },
      "off": {
        "feedback": 0,
        "panel": 0,
        "dialog": 0
      },
      "curve": [
        0.2,
        0,
        0,
        1
      ]
    },
    "contrast": {
      "text": 4.5,
      "large": 3,
      "control": 3,
      "focus": 3,
      "enhancedText": 7
    }
  },
  "app": "Renovo",
  "allowedThemes": [
    "monochrome"
  ],
  "showThemePicker": false,
  "themeTokens": {
    "monochrome": {
      "name": "Monochrome",
      "variant": "standard",
      "typography": {
        "heading": "IBM Plex Sans",
        "ui": "IBM Plex Sans"
      },
      "radius": {
        "control": 8,
        "panel": 12
      },
      "colors": {
        "light": {
          "bg": "#F3F3F3",
          "panelbg": "#FFFFFF",
          "fg": "#151515",
          "accent": "#161616",
          "alt": "#909090",
          "ink": "#ffffff",
          "sel": "#d7d7d7",
          "muted": "#464646"
        },
        "dark": {
          "bg": "#111111",
          "panelbg": "#242424",
          "fg": "#FAFAFA",
          "accent": "#F5F5F5",
          "alt": "#969696",
          "ink": "#090910",
          "sel": "#484848",
          "muted": "#c7c7c7"
        }
      },
      "roles": {
        "light": {
          "canvas": "#F3F3F3",
          "panel": "#FFFFFF",
          "raised": "#FFFFFF",
          "text": "#151515",
          "muted": "#464646",
          "border": "#46464655",
          "controlBorder": "#464646",
          "primary": "#161616",
          "onPrimary": "#ffffff",
          "hover": "#d7d7d7",
          "pressed": "#d7d7d7",
          "selection": "#d7d7d7",
          "onSelection": "#151515",
          "focus": "#151515",
          "success": "#161616",
          "warning": "#161616",
          "error": "#161616",
          "secondary": "#909090",
          "sliderFill": "#161616"
        },
        "dark": {
          "canvas": "#111111",
          "panel": "#242424",
          "raised": "#242424",
          "text": "#FAFAFA",
          "muted": "#c7c7c7",
          "border": "#c7c7c755",
          "controlBorder": "#c7c7c7",
          "primary": "#F5F5F5",
          "onPrimary": "#090910",
          "hover": "#484848",
          "pressed": "#484848",
          "selection": "#484848",
          "onSelection": "#FAFAFA",
          "focus": "#FAFAFA",
          "success": "#F5F5F5",
          "warning": "#F5F5F5",
          "error": "#F5F5F5",
          "secondary": "#969696",
          "sliderFill": "#F5F5F5"
        }
      },
      "components": {
        "controls": {
          "button": {
            "background": "primary",
            "text": "onPrimary",
            "labelAlign": "center"
          },
          "switch": {
            "height": 26,
            "checkedPosition": "end",
            "uncheckedPosition": "start",
            "width": 46,
            "thumb": "circle"
          },
          "checkbox": {
            "checkedIcon": "check",
            "mixedIcon": "minus"
          },
          "radio": {
            "selection": "single"
          },
          "states": {
            "hover": [
              "hover",
              "onSelection"
            ],
            "pressed": [
              "pressed",
              "onSelection"
            ],
            "disabled": {
              "interactive": false,
              "border": "dashed"
            }
          },
          "surface": "flat"
        },
        "fields": {
          "input": {
            "background": "panel",
            "text": "text",
            "placeholder": "muted",
            "border": "controlBorder"
          },
          "dropdown": {
            "background": "panel",
            "text": "text",
            "optionBackground": "panel",
            "optionText": "text",
            "scheme": "activeMode"
          },
          "password": {
            "revealScope": "field",
            "hideOnThemeChange": true
          },
          "slider": {
            "trackHeight": 6,
            "fill": "primary",
            "retainLastValidValue": true,
            "thumb": "circle",
            "size": [
              22,
              22
            ]
          },
          "invalid": {
            "border": "dashed",
            "message": true
          }
        },
        "navigation": {
          "compactMaxWidth": 530,
          "compact": "bottom",
          "wide": "sidebar",
          "tabs": {
            "keyboard": [
              "ArrowLeft",
              "ArrowRight",
              "Home",
              "End"
            ]
          },
          "contextMenu": {
            "closeKey": "Escape",
            "restoreFocus": true
          },
          "preserve": [
            "route",
            "history",
            "tab",
            "selection",
            "scroll",
            "input",
            "focus"
          ],
          "indicator": "line",
          "thickness": 3
        },
        "feedback": {
          "dialog": {
            "initialFocus": "cancel",
            "restoreFocus": true,
            "escape": "cancel"
          },
          "toast": {
            "durationMs": 5200,
            "pauseOnHover": true,
            "pauseOnFocus": true,
            "dismissible": true
          },
          "tooltip": {
            "triggers": [
              "hover",
              "focus",
              "tap"
            ],
            "closeKey": "Escape"
          },
          "status": {
            "success": "check",
            "warning": "triangle",
            "error": "disconnected",
            "empty": "folder",
            "requireText": true
          },
          "progress": {
            "showPercent": true,
            "reducedMotion": "staticIndicator",
            "retainProgressOnRetry": true
          },
          "loader": {
            "shape": "ring",
            "periodMs": 1100
          }
        },
        "collections": {
          "views": [
            "list",
            "grid",
            "table"
          ],
          "list": {
            "optionalThumbnail": true,
            "thumbnailSize": 56,
            "compactThumbnailSize": 44
          },
          "grid": {
            "gap": 16,
            "compactGap": 11,
            "singleColumnMaxWidth": 350
          },
          "table": {
            "sortableHeaders": true,
            "overflow": "horizontal"
          },
          "accordion": {
            "maxExpanded": 1
          },
          "badge": {
            "requireText": true
          },
          "filters": {
            "combineGroups": "and",
            "combineWithinGroup": "or"
          },
          "pagination": {
            "resetOn": [
              "query",
              "filter",
              "sort"
            ],
            "clampAfterRemoval": true
          },
          "preserveOnViewChange": [
            "query",
            "filters",
            "sort",
            "page",
            "expandedId",
            "selection"
          ],
          "activeChip": "underline",
          "lineWidth": 3
        }
      }
    }
  },
  "spacing": {
    "gap": 12,
    "pad": 16,
    "margin": 24,
    "control": 40,
    "row": 48
  },
  "motion": {
    "feedbackMs": 120,
    "panelMs": 180,
    "dialogMs": 240,
    "respectReducedMotion": true
  },
  "appColors": {
    "changedText": {
      "label": "Geänderter Dateiname",
      "usage": "text",
      "base": "#FF903D",
      "adjustment": "auto",
      "values": {
        "monochrome": {
          "dark": {
            "normal": "#FF903D",
            "selected": "#FF9F57"
          },
          "light": {
            "normal": "#B0632A",
            "selected": "#8B4E21"
          }
        }
      }
    }
  }
}
