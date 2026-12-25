from django.contrib import admin

from .models import Article, Category


@admin.register(Category)
class CategoryAdmin(admin.ModelAdmin):
    search_fields = ["name"]


@admin.register(Article)
class ArticleAdmin(admin.ModelAdmin):
    list_display = ["title", "category", "published", "created"]
    list_filter = ["published", "category"]
    list_editable = ["published"]
    search_fields = ["title", "text"]
    prepopulated_fields = {"slug": ["title"]}
    date_hierarchy = "created"
