from django.views.generic import DetailView, ListView

from .models import Article


class ArticleList(ListView):
    queryset = Article.objects.filter(published=True).select_related("category")
    paginate_by = 10


class ArticleDetail(DetailView):
    queryset = Article.objects.filter(published=True).select_related("category")
