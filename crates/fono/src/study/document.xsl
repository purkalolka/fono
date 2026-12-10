<?xml version="1.0" encoding="UTF-8"?>
<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
  xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:sw="http://purl.oclc.org/ooxml/wordprocessingml/main">
  <xsl:output method="text" encoding="UTF-8"/>
  <xsl:template match="/">
    <xsl:apply-templates select="w:document/w:body | sw:document/sw:body"/>
  </xsl:template>
  <xsl:template match="w:p | sw:p">
    <xsl:if test="starts-with(w:pPr/w:pStyle/@w:val, 'Heading') or w:pPr/w:pStyle/@w:val='Title' or starts-with(sw:pPr/sw:pStyle/@sw:val, 'Heading') or sw:pPr/sw:pStyle/@sw:val='Title'">
      <xsl:text>## </xsl:text>
    </xsl:if>
    <xsl:apply-templates/>
    <xsl:choose>
      <xsl:when test="ancestor::w:tc or ancestor::sw:tc"><xsl:text> </xsl:text></xsl:when>
      <xsl:otherwise><xsl:text>&#10;</xsl:text></xsl:otherwise>
    </xsl:choose>
  </xsl:template>
  <xsl:template match="w:tc | sw:tc"><xsl:apply-templates/><xsl:text> | </xsl:text></xsl:template>
  <xsl:template match="w:tr | sw:tr"><xsl:apply-templates/><xsl:text>&#10;</xsl:text></xsl:template>
  <xsl:template match="w:t | sw:t"><xsl:value-of select="."/></xsl:template>
  <xsl:template match="w:tab | sw:tab"><xsl:text>&#9;</xsl:text></xsl:template>
  <xsl:template match="w:br | sw:br"><xsl:text>&#10;</xsl:text></xsl:template>
  <xsl:template match="text()"/>
</xsl:stylesheet>
