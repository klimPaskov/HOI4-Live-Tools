/* command rows: the command-row family files, one per family (see gcmds.h). Included several times; each
 * includer defines only the row kinds it takes (G_FAMILY, G_SPEC, G_RANGE, G_STR, G_READ), the rest expand to nothing here.
 * No include guard on purpose. */
#ifndef G_FAMILY
#define G_FAMILY(...)
#define G_AUTO_FAMILY
#endif
#ifndef G_SPEC
#define G_SPEC(...)
#define G_AUTO_SPEC
#endif
#ifndef G_RANGE
#define G_RANGE(...)
#define G_AUTO_RANGE
#endif
#ifndef G_STR
#define G_STR(...)
#define G_AUTO_STR
#endif
#ifndef G_READ
#define G_READ(...)
#define G_AUTO_READ
#endif
#ifndef G_VLIST
#define G_VLIST(...)
#define G_AUTO_VLIST
#endif
#if __has_include("g_plan.inc")
#include "g_plan.inc"
#endif
#if __has_include("g_division.inc")
#include "g_division.inc"
#endif
#if __has_include("g_airdeploy.inc")
#include "g_airdeploy.inc"
#endif
#if __has_include("g_fleet.inc")
#include "g_fleet.inc"
#endif
#if __has_include("g_template.inc")
#include "g_template.inc"
#endif
#if __has_include("g_template_build.inc")
#include "g_template_build.inc"
#endif
#if __has_include("g_design.inc")
#include "g_design.inc"
#endif
#if __has_include("g_trade.inc")
#include "g_trade.inc"
#endif
#if __has_include("g_intel.inc")
#include "g_intel.inc"
#endif
#if __has_include("g_peace.inc")
#include "g_peace.inc"
#endif
#if __has_include("g_advisors.inc")
#include "g_advisors.inc"
#endif
#ifdef G_AUTO_FAMILY
#undef G_FAMILY
#undef G_AUTO_FAMILY
#endif
#ifdef G_AUTO_SPEC
#undef G_SPEC
#undef G_AUTO_SPEC
#endif
#ifdef G_AUTO_RANGE
#undef G_RANGE
#undef G_AUTO_RANGE
#endif
#ifdef G_AUTO_STR
#undef G_STR
#undef G_AUTO_STR
#endif
#ifdef G_AUTO_READ
#undef G_READ
#undef G_AUTO_READ
#endif
#ifdef G_AUTO_VLIST
#undef G_VLIST
#undef G_AUTO_VLIST
#endif
